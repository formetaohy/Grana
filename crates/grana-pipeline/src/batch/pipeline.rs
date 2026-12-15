use std::path::Path;
use std::sync::Arc;

use grana_animation::Timeline;
use grana_display::Camera;
use grana_exec::Cancel;
use grana_image::{Format, Image, Source};
use grana_measure::{ColocPair, ColocSeries};
use grana_mesh::Format as MeshFormat;
use grana_project::{Export, NamedView, Project, Source as ProjectSource, ViewState};
use grana_scene::{
    Dataset, MaskFilter, Measure, ObjectKind, ObjectParams, ObjectSetId, Scene, slug,
};
use grana_store::SPILL_BUDGET;
use grana_store::SpillStore;
use grana_volume::Pyramid;

use grana_i18n::Fault;
use grana_i18n::stage::Stage;

use crate::capture::{Capture, CaptureRequest, Kind as CaptureKind};
use crate::channels::Channels;
use crate::event::Event as RunEvent;
use crate::label::Labeling;
use crate::mesh::{self, Export as MeshExport};
use crate::run;
use grana_protocol::{Protocol, ProtocolError, SnapshotSpec, Step, ViewSpec};

use super::channel;
use super::profile;
use super::resume::{LabelArtifact, Record, artifact_of, build, label_of};
use super::sholl;
use super::{DatasetEntry, Event, Progress, RESULT, Task};

pub(super) struct Report {
    pub(super) objects: usize,
    pub(super) detail: String,
    pub(super) quality: Vec<grana_report::Quality>,
    pub(super) labels: Vec<LabelArtifact>,
    pub(super) voxel: [f32; 3],
    pub(super) calibration: grana_volume::Calibration,
}

pub(super) fn analyse(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    output: &Path,
) -> Result<Report, Fault> {
    let folder = output.join(dataset.folder());
    let atomic = grana_file::Atomic::directory(&folder).map_err(|error| Fault::Create {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    if let Err(fault) = super::manifest::carry_correction(&folder, atomic.staging()) {
        drop(atomic);
        return Err(fault);
    }
    let report = match write_dataset(task, dataset, atomic.staging()) {
        Ok(report) => report,
        Err(fault) => {
            drop(atomic);
            return Err(fault);
        }
    };
    atomic.commit().map_err(|error| Fault::Write {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(report)
}

fn write_dataset(task: &Task<'_>, dataset: &DatasetEntry, folder: &Path) -> Result<Report, Fault> {
    let path = dataset.image_path();
    let scene = dataset.image_scene();
    let source = match grana_image::series_group(path, scene).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })? {
        Some(group) => Source::file_group(path.to_path_buf(), scene, group),
        None => Source::file_series(path.to_path_buf(), scene),
    };
    let reader = Arc::new(Image::open(&source).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?);
    let store =
        SpillStore::temporary(SPILL_BUDGET).map_err(|error| Fault::external(error.to_string()))?;
    let name = dataset.title();
    let mut artifacts = artifacts(task.protocol, &name, task.project, task.channels);
    let mut scene = Scene::new(dataset_of(reader.format(), &name, reader.pyramid()));
    let infos = task
        .protocol
        .derived_infos(reader.pyramid().channels())
        .map_err(|error| Fault::external(error.to_string()))?;
    scene
        .set_derived_layout(infos)
        .map_err(|error| Fault::external(error.to_string()))?;
    let staged = task
        .protocol
        .stage(&mut scene)
        .map_err(|error: ProtocolError| Fault::external(error.to_string()))?;
    let derived = task
        .protocol
        .derived_specs(&scene, &staged)
        .map_err(|error| Fault::external(error.to_string()))?;
    scene
        .bind_derived(derived)
        .map_err(|error| Fault::external(error.to_string()))?;
    let channels = Channels::analysis(Arc::clone(&reader), &scene);
    let mut run = Run {
        task,
        dataset,
        channels,
        store: &store,
        folder,
        scene,
        sets: staged.sets().to_vec(),
        pairs: staged.pairs().to_vec(),
        progress: Progress {
            index: task.index,
            events: task.events,
            cancel: task.cancel,
            gate: task.gate,
        },
    };
    let mut measure = Measure::new();
    for step in staged.steps() {
        if !task.gate.hold(task.cancel) {
            return Err(Fault::Cancelled);
        }
        match step {
            Step::Drift {
                channel,
                reference,
                warps,
            } => run.align(*channel, *reference, warps)?,
            Step::Register { reference, warps } => run.register(*reference, warps)?,
            Step::Detect {
                set,
                mask,
                mask_radius,
                filter,
            } => run.detect(*set, *mask, *mask_radius, *filter)?,
            Step::Import { set } => run.import(*set)?,
            Step::Localize { set, molecules } => run.localize(*set, molecules)?,
            Step::Filter { set, .. } => run.refilter(*set)?,
            Step::Copy { set, source } => run.copy(*set, *source)?,
            Step::Transform {
                set,
                source,
                pinned,
                params,
            } => run.transform(*set, *source, pinned, params)?,
            Step::Edit { set, .. } => run.edit(*set)?,
            Step::Merge { set, part } => run.merge(*set, *part)?,
            Step::Relation {
                source,
                target,
                shift,
                ..
            } => run.relate(*source, *target, *shift)?,
            Step::Coloc {
                pair,
                mask,
                mask_radius,
                filter,
            } => run.colocalize(*pair, *mask, *mask_radius, *filter)?,
            Step::ObjectColoc { set, pair } => run.object_coloc(*set, *pair)?,
            Step::Labels { set } => run.label(*set)?,
            Step::Present => {
                task.protocol
                    .present_measure(&run.sets, &mut measure, &run.scene)?;
                measure.apply(&mut run.scene);
            }
        }
    }
    if let Some(composition) = task.protocol.composition() {
        run.compose(&run.sets, composition)?;
    }
    let Run {
        mut scene,
        sets,
        channels,
        ..
    } = run;
    let channels = Arc::new(channels);
    scene.sync_masks();
    if task.channels {
        channel::write(task, &scene, &channels, folder)?;
    }
    let mut objects = 0usize;
    let mut detail = Vec::new();
    let mut quality = Vec::new();
    let keys = grana_report::keys(
        &scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>(),
    );
    for (index, spec) in task.protocol.sets().iter().enumerate() {
        let table = scene.table(sets[index], spec.group(), spec.aggregate())?;
        let resolved = spec
            .measure()
            .map(|measure| measure.resolve(&table))
            .transpose()
            .map_err(Fault::external)?;
        let mut rows = match &resolved {
            Some(resolved) => table.matching(&resolved.filters, resolved.lasso.as_ref(), None),
            None => table.matching(&[], None, None),
        };
        if let Some(region) = scene.region_scope() {
            let positions = table.position_columns();
            rows.retain(|row| {
                positions
                    .as_ref()
                    .and_then(|held| held.at(*row as usize))
                    .is_none_or(|position| region.contains(glam::Vec3::from(position)))
            });
        }
        if let Some((column, descending)) = resolved.as_ref().and_then(|resolved| resolved.sort) {
            table.sort(&mut rows, column, descending);
        }
        let file = format!("{}-{}.csv", spec.key(), spec.group().key());
        stream(&folder.join(&file), &table, &rows)?;
        objects += rows.len();
        let curation = scene
            .objects
            .get(sets[index])
            .map(|set| set.curation().clone())
            .unwrap_or_default();
        let removed = curation.removal_count();
        let pending = curation.pending();
        let dropped = curation.dropped();
        let mut line = format!("{}={}", spec.name(), rows.len());
        if removed > 0 {
            line.push_str(&format!(" ({} removed by hand)", removed));
        }
        if pending > 0 {
            line.push_str(&format!(" ({pending} awaiting a matching object)"));
        }
        if dropped > 0 {
            line.push_str(&format!(" ({} manual edits dropped)", dropped));
        }
        detail.push(line);
        let object = scene
            .objects
            .get(sets[index])
            .expect("the batch measures its detected set");
        let compare = spec.measure().map_or(&[][..], |measure| measure.compare());
        quality.push(
            grana_report::quality_of(
                &table,
                &rows,
                &grana_report::QualityInput {
                    dataset: &name,
                    group: dataset.group(),
                    key: spec.key(),
                    name: spec.name(),
                    kind: object.kind().name(),
                    channel: object.channel(),
                },
                &keys,
                compare,
            )
            .map_err(|error| Fault::external(error.to_string()))?,
        );
    }
    for set in scene.objects.iter() {
        for relation in set.relations() {
            let Some(target) = scene.objects.get(relation.target()) else {
                continue;
            };
            if relation.computed() == 0 {
                continue;
            }
            let file = grana_measure::PairExport::file_name(
                set.key().as_str(),
                target.key().as_str(),
                relation.shift(),
            );
            let mut export = grana_measure::PairExport::new(
                scene.dataset.frame_interval(),
                set.key().as_str(),
                target.key().as_str(),
            );
            for (time, frame) in relation.frames() {
                export.push(time, frame);
            }
            write(&folder.join(&file), &export.text())?;
            artifacts.push(file);
        }
    }
    let mut pages = Vec::new();
    if scene
        .annotations
        .iter()
        .any(|annotation| annotation.kind().tag() == grana_scene::AnnotationTag::Point)
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::MeasuringPoints(reader.name().to_string()),
        });
        let table = crate::points::table(&scene, &channels)?;
        let rows = (0..table.rows() as u32).collect::<Vec<_>>();
        stream(&folder.join("points-objects.csv"), &table, &rows)?;
        artifacts.push("points-objects.csv".to_string());
    }
    if scene
        .annotations
        .iter()
        .any(|annotation| annotation.profile().is_some())
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Profiles(reader.name().to_string()),
        });
        pages.extend(profile::write(&scene, folder, language())?);
    }
    if scene
        .objects
        .iter()
        .any(|set| set.kind() == ObjectKind::Filaments && set.detected() > 0)
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Sholl(reader.name().to_string()),
        });
        pages.extend(sholl::write(&scene, folder, language(), &mut artifacts)?);
    }
    if task.protocol.coloc().is_some() {
        let channels = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>();
        let tints = scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.tint())
            .collect::<Vec<_>>();
        for result in scene.coloc.results() {
            let pair = result.pair();
            let stem = format!(
                "coloc-{}-{}",
                slug(&channels[pair.a()]),
                slug(&channels[pair.b()])
            );
            write(
                &folder.join(format!("{stem}.csv")),
                &result.series().csv(result.thresholds()),
            )?;
            artifacts.push(format!("{stem}.csv"));
            let page = colocalization(
                result,
                &channels[pair.a()],
                &channels[pair.b()],
                [tints[pair.a()], tints[pair.b()]],
                &name,
                language(),
            );
            grana_page::write_page(&page, &folder.join(format!("{stem}.svg")))?;
            artifacts.push(format!("{stem}.svg"));
            pages.push(page);
        }
    }
    if task
        .protocol
        .sets()
        .iter()
        .any(|spec| !spec.meshes().is_empty())
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Meshes(reader.name().to_string()),
        });
        for (index, spec) in task.protocol.sets().iter().enumerate() {
            let stem = format!("{}-{}", slug(&name), spec.key());
            for time in 0..scene.frame_count() {
                for format in spec.meshes() {
                    let file = match format {
                        MeshFormat::Stl => format!("{stem}-t{time:04}"),
                        format => format!("{stem}-t{time:04}.{}", format.extension()),
                    };
                    let path = folder.join(&file);
                    match mesh::write(&scene, sets[index], time, *format, &path)? {
                        MeshExport::Written => artifacts.push(file),
                        MeshExport::Empty => {}
                    }
                }
            }
        }
    }
    let mut labels = Vec::new();
    for set in scene.objects.iter() {
        if let Some(export) = set.label_export() {
            labels.push(label_of(Path::new(export.path()), task.cancel)?);
        }
    }
    let report = Report {
        objects,
        detail: detail.join("; "),
        quality,
        labels,
        voxel: scene.dataset.voxel_size().to_array(),
        calibration: scene.dataset.pyramid().calibration(),
    };
    if let Some(spec) = task.protocol.snapshot() {
        let capture = task.capture.ok_or(Fault::NoRenderer)?;
        let render = Channels::render(Arc::clone(&reader), &scene);
        let time = task
            .protocol
            .view()
            .map_or(scene.time(), |view| view.time());
        scene.set_time(time.min(scene.frame_count() - 1));
        let stems = capture_stems(task.protocol);
        if spec.views().is_empty() {
            let _ = task.events.send(Event::Step {
                index: task.index,
                label: Stage::Captures(reader.name().to_string()),
            });
            let view = view_state(task.protocol.view(), &scene);
            ViewCapture {
                capture,
                render: &render,
                scene: &scene,
                spec: &spec,
                cancel: task.cancel,
                folder,
            }
            .view(view, &stems[0])?;
        } else {
            for (name, stem) in spec.views().iter().zip(&stems) {
                let named = task
                    .protocol
                    .named_view(name)
                    .expect("a checked protocol names its views");
                let time = named.view().time().min(scene.frame_count() - 1);
                scene.set_time(time);
                let _ = task.events.send(Event::Step {
                    index: task.index,
                    label: Stage::View {
                        name: name.to_string(),
                        dataset: reader.name().to_string(),
                    },
                });
                let view = view_state(Some(named.view()), &scene);
                ViewCapture {
                    capture,
                    render: &render,
                    scene: &scene,
                    spec: &spec,
                    cancel: task.cancel,
                    folder,
                }
                .view(view, stem)?;
            }
            scene.set_time(time.min(scene.frame_count() - 1));
        }
    }
    let mut recorded = Vec::new();
    if let Some(spec) = task.protocol.snapshot() {
        let plate = dataset.plate();
        for (index, stem) in capture_stems(task.protocol).iter().enumerate() {
            let file = folder.join(format!("snapshot{stem}.png"));
            let mut detail = dataset.scene_label();
            if let Some(view) = spec.views().get(index) {
                if !detail.is_empty() {
                    detail.push_str(" · ");
                }
                detail.push_str(view);
            }
            recorded.push(grana_page::Recorded::picture(
                &file,
                &dataset.title(),
                &detail,
                Some(&plate),
            )?);
        }
    }
    recorded.extend(pages.iter().map(grana_page::Recorded::of));
    grana_page::Recorded::write(&folder.join(super::PAGES), &recorded)?;
    if task.project {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Project(reader.name().to_string()),
        });
        let fingerprint = channels
            .image()
            .fingerprint()
            .map_err(|error| Fault::external(error.to_string()))?;
        let project = Project::capture(
            &scene,
            &measure,
            ProjectSource::File {
                name: name.clone(),
                path: dataset.path().to_path_buf(),
                series: dataset.scene(),
            },
            view_state(task.protocol.view(), &scene),
            task.protocol
                .views()
                .iter()
                .map(|named| {
                    NamedView::new(
                        named.name().to_string(),
                        view_state(Some(named.view()), &scene),
                    )
                })
                .collect(),
            Vec::new(),
            fingerprint,
        );
        let file = format!("{}.grana", slug(&name));
        let mut progress = |done: usize, total: usize| {
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        };
        project
            .write(&folder.join(&file), task.cancel, &mut progress)
            .map_err(|error| Fault::Write {
                path: folder.join(&file).display().to_string(),
                detail: error.to_string(),
            })?;
    }
    let mut entries = Vec::with_capacity(artifacts.len() + 1);
    for name in &artifacts {
        entries.push(artifact_of(folder, name, task.cancel)?);
    }
    entries.push(artifact_of(folder, super::PAGES, task.cancel)?);
    let record = toml::to_string(&Record {
        protocol: task.digest,
        build: build(),
        content: task.evidence.content,
        bytes: task.evidence.bytes,
        artifacts: entries,
        labels: report.labels.clone(),
        objects: report.objects,
        detail: report.detail.clone(),
        quality: report.quality.clone(),
        voxel: report.voxel,
        calibration: grana_archive::calibration_name(report.calibration).to_string(),
    })
    .map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    write(&folder.join(RESULT), &record)?;
    Ok(report)
}

struct Run<'a, 'b> {
    task: &'b Task<'a>,
    dataset: &'b DatasetEntry,
    channels: Channels,
    store: &'b Arc<SpillStore>,
    folder: &'b Path,
    scene: Scene,
    sets: Vec<ObjectSetId>,
    pairs: Vec<ColocPair>,
    progress: Progress<'a>,
}

impl Run<'_, '_> {
    fn align(
        &mut self,
        channel: usize,
        reference: u32,
        warps: &[grana_warp::Warp],
    ) -> Result<(), Fault> {
        let task = self.task;
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Aligning(self.channels.name().to_string()),
        });
        self.scene
            .set_drift(grana_scene::Drift::new(channel, reference, warps.to_vec()))?;
        Ok(())
    }

    fn register(&mut self, reference: usize, warps: &[grana_warp::Warp]) -> Result<(), Fault> {
        let task = self.task;
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Registering(self.scene.dataset.channels()[reference].name().to_string()),
        });
        self.scene
            .set_registration(grana_scene::Registration::new(reference, warps.to_vec()))?;
        let reader = self.channels.image_shared();
        self.channels = Channels::analysis(reader, &self.scene);
        Ok(())
    }

    fn detect(
        &mut self,
        id: ObjectSetId,
        mask: Option<ObjectSetId>,
        mask_radius: f32,
        filter: Option<MaskFilter>,
    ) -> Result<(), Fault> {
        let task = self.task;
        self.scene.set_mask(mask);
        self.scene.set_mask_radius(mask_radius);
        self.scene.set_mask_filter(filter);
        let roi = match mask {
            None => None,
            Some(mask) => {
                let detected = self
                    .scene
                    .objects
                    .get(mask)
                    .is_some_and(|set| set.detected() > 0);
                if !detected {
                    let name = self
                        .scene
                        .objects
                        .get(mask)
                        .map_or("the analysis mask", |set| set.name());
                    let set = self.name(id);
                    return Err(Fault::MaskedEmpty {
                        set,
                        mask: name.to_string(),
                    });
                }
                self.scene
                    .mask_frames()
                    .map_err(|error| Fault::external(error.to_string()))?
            }
        };
        let object = self
            .scene
            .objects
            .get(id)
            .expect("the staged object set exists");
        let name = object.name().to_string();
        let channel = object.channel();
        let params = object.params();
        let segmented = object.provenance().segment().cloned();
        let seeds = self.scene.seed_frames(id)?;
        let seed_source = self.scene.seed_source(id);
        let sources = seed_source.map(|source| {
            self.scene
                .objects
                .get(source)
                .expect("the staged seed source exists")
                .source()
        });
        let policy = match seed_source {
            Some(_) => crate::SeedPolicy::Sourced,
            None if seeds.iter().any(|frame| !frame.is_empty()) => crate::SeedPolicy::Strict,
            None => crate::SeedPolicy::Unseeded,
        };
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Detecting(name.to_string()),
        });
        let region = self.scene.region;
        let drifts = self.scene.drifts().clone();
        let store = Arc::clone(self.store);
        let ids = self
            .scene
            .objects
            .get(id)
            .map(|set| set.id_source())
            .ok_or_else(|| Fault::LeftScene {
                name: name.to_string(),
            })?;
        let progress = &self.progress;
        let channels = &self.channels;
        arrive(&mut self.scene, id, progress, &mut |_| {}, |sink| {
            match (segmented, params) {
                (Some(params), _) => run::segment(
                    channels,
                    run::SegmentRequest::new(
                        channel,
                        ids.clone(),
                        params,
                        region,
                        drifts.clone(),
                        roi,
                    )
                    .with_seeds(seeds),
                    task.cancel,
                    sink,
                ),
                (None, ObjectParams::Cells(params)) => {
                    let sources = sources.ok_or_else(|| Fault::CellNoNucleus {
                        name: name.to_string(),
                    })?;
                    run::grow(
                        channels,
                        run::GrowRequest::new(
                            channel,
                            ids.clone(),
                            params,
                            region,
                            drifts.clone(),
                            roi,
                            sources,
                        ),
                        task.cancel,
                        sink,
                    )
                }
                (None, params) => run::detect(
                    channels,
                    run::DetectRequest::new(
                        channel,
                        params,
                        region,
                        run::DetectSources {
                            roi,
                            drifts: drifts.clone(),
                            budget: grana_analysis::Budget::new(task.workers),
                            store,
                            ids: ids.clone(),
                        },
                    )
                    .with_seeds(seeds, policy),
                    task.cancel,
                    sink,
                ),
            }
        })?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        self.scene.apply_curation(id)?;
        self.track(id)
    }

    fn import(&mut self, id: ObjectSetId) -> Result<(), Fault> {
        let provenance = self
            .scene
            .objects
            .get(id)
            .map(|set| set.provenance().clone())
            .ok_or(Fault::SetLeft)?;
        match provenance {
            grana_scene::Provenance::Imported { label } => self.import_labels(id, &label)?,
            grana_scene::Provenance::Interop { file, .. }
                if grana_format::readout::localization::has_extension(Path::new(&file)) =>
            {
                self.import_localizations(id, &file)?;
            }
            grana_scene::Provenance::Interop { .. } | grana_scene::Provenance::Attached { .. } => {
                return Err(Fault::TrackImport);
            }
            grana_scene::Provenance::Detection
            | grana_scene::Provenance::Traced { .. }
            | grana_scene::Provenance::Segmented { .. }
            | grana_scene::Provenance::Filtered { .. }
            | grana_scene::Provenance::Copied { .. }
            | grana_scene::Provenance::Edited { .. }
            | grana_scene::Provenance::Masked { .. }
            | grana_scene::Provenance::Transformed { .. }
            | grana_scene::Provenance::Merged { .. } => {
                return Err(Fault::NoLabelImageNamed);
            }
        }
        self.scene
            .apply_curation(id)
            .map_err(|error| Fault::external(error.to_string()))?;
        let carried = self
            .scene
            .objects
            .get(id)
            .is_some_and(|set| set.tracks().is_some());
        if carried {
            return Ok(());
        }
        self.track(id)
    }

    fn import_labels(&mut self, id: ObjectSetId, label: &str) -> Result<(), Fault> {
        let task = self.task;
        let name = self.name(id);
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Importing(name.to_string()),
        });
        let reader = &self.channels;
        let drifts = self.scene.drifts().clone();
        let channel = self.scene.objects.get(id).map_or(0, |set| set.channel());
        let ids = self
            .scene
            .objects
            .get(id)
            .map(|set| set.id_source())
            .ok_or_else(|| Fault::LeftScene {
                name: name.to_string(),
            })?;
        let progress = &self.progress;
        arrive(&mut self.scene, id, progress, &mut |_| {}, |sink| {
            crate::run::import(
                reader,
                crate::run::ImportRequest::new(channel, label, drifts.clone(), ids.clone()),
                task.cancel,
                sink,
            )
        })?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        Ok(())
    }

    fn import_localizations(&mut self, id: ObjectSetId, file: &str) -> Result<(), Fault> {
        let task = self.task;
        let name = self.name(id);
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::ImportingLocalizations(name.to_string()),
        });
        let reader = &self.channels;
        let alignment = self.alignment(id)?;
        let ids = self
            .scene
            .objects
            .get(id)
            .map(|set| set.id_source())
            .ok_or_else(|| Fault::LeftScene {
                name: name.to_string(),
            })?;
        let progress = &self.progress;
        let mut localization = None;
        let mut extra = |event| {
            if let RunEvent::Localization {
                pixel,
                width,
                height,
                volume,
                photons,
                alignment,
            } = event
            {
                localization = Some((pixel, width, height, volume, photons, alignment));
            }
        };
        arrive(&mut self.scene, id, progress, &mut extra, |sink| {
            crate::run::localization(
                reader,
                crate::run::LocalizationRequest::new(file, alignment, ids.clone()),
                task.cancel,
                sink,
            )
        })?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let (pixel, width, height, volume, photons, alignment) =
            localization.ok_or_else(|| Fault::LocalizationEmpty {
                name: name.to_string(),
            })?;
        let spec = grana_object::LocalizationSpec::cover(self.scene.frame_count());
        self.scene.set_localization(
            id,
            grana_scene::LocalizationSource::new(pixel, width, height, volume, photons, spec),
        );
        self.scene.objects.align(id, alignment);
        self.scene
            .rebuild_molecule_tracks(id)
            .map_err(|error| Fault::external(error.to_string()))?;
        Ok(())
    }

    fn alignment(&self, id: ObjectSetId) -> Result<grana_scene::Alignment, Fault> {
        let channel = self.scene.objects.get(id).ok_or(Fault::SetLeft)?.channel();
        Ok(grana_scene::Alignment::new(
            channel,
            self.scene.drift(channel).cloned().unwrap_or_default(),
            self.scene.registration().clone(),
        ))
    }

    fn localize(
        &mut self,
        id: ObjectSetId,
        molecules: &grana_protocol::MoleculesSpec,
    ) -> Result<(), Fault> {
        let filter = molecules.filter();
        if filter.photons() > 0.0 {
            let supported = self
                .scene
                .objects
                .get(id)
                .and_then(|object| object.localization())
                .is_some_and(|source| source.photons());
            if !supported {
                return Err(Fault::PhotonMissing {
                    name: self.name(id),
                });
            }
        }
        self.scene
            .set_localization_spec(id, molecules.localization());
        self.scene
            .set_localization_clusters(id, molecules.clusters());
        self.scene
            .set_localization_group_colored(id, molecules.group_colored());
        self.scene
            .set_localization_projected(id, molecules.projected());
        if molecules.clustered() {
            self.cluster(id, molecules.clusters())?;
        }
        self.superres(id, molecules)
    }

    fn superres(
        &mut self,
        id: ObjectSetId,
        molecules: &grana_protocol::MoleculesSpec,
    ) -> Result<(), Fault> {
        let spec = molecules.localization().fitted(self.scene.frame_count());
        let Some(object) = self.scene.objects.get(id) else {
            return Err(Fault::SetLeft);
        };
        let Some(source) = object.localization() else {
            return Err(Fault::NoLocalizationTable {
                name: object.name().to_string(),
            });
        };
        let name = object.name().to_string();
        let key = object.key().as_str().to_string();
        let window = run::LocalizationWindow::of(object, spec.frames())?;
        if window.is_empty() {
            return Err(Fault::LocalizationNoFrames);
        }
        let pixel = source.pixel() * 0.001;
        let tint = object.color();
        let opacity = object.opacity();
        let path = self.folder.join(format!("{key}-superres.ome.tif"));
        let _ = self.task.events.send(Event::Step {
            index: self.task.index,
            label: Stage::SuperResolutionRender(name.to_string()),
        });
        let request = run::LocalizationImageRequest::new(
            window.clone(),
            spec,
            pixel,
            self.scene.dataset.pyramid().calibration(),
            &name,
            0,
            &path,
        )?;
        let progress = &self.progress;
        let preview = run::localization_image(request, self.task.cancel, &mut |event| {
            if let RunEvent::Progress { done, total, .. } = event
                && progress.hold()
            {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
        })?;
        if self.task.protocol.snapshot().is_none() {
            return Ok(());
        }
        if let Some(preview) = preview {
            let overlay = run::localization_overlay(&preview, tint, opacity);
            self.scene.overlays.set(id, overlay);
        }
        Ok(())
    }

    fn compose(
        &self,
        sets: &[ObjectSetId],
        composition: &grana_protocol::CompositionSpec,
    ) -> Result<(), Fault> {
        let mut sources = Vec::with_capacity(composition.sets().len());
        for key in composition.sets() {
            let index = self
                .task
                .protocol
                .sets()
                .iter()
                .position(|spec| spec.key() == key.as_str())
                .ok_or_else(|| Fault::CompositionMissing { key: key.clone() })?;
            let object = self.scene.objects.get(sets[index]).ok_or(Fault::SetLeft)?;
            let source = object
                .localization()
                .ok_or_else(|| Fault::CompositionTable { key: key.clone() })?;
            let spec = source.spec().fitted(self.scene.frame_count());
            sources.push(run::CompositionSource::new(
                run::LocalizationWindow::of(object, spec.frames())?,
                spec,
                object.color(),
            ));
        }
        let name = self.scene.dataset.name().to_string();
        let path = self.folder.join(grana_protocol::CompositionSpec::FILE);
        let request = run::LocalizationCompositionRequest::new(
            sources,
            &name,
            self.scene.dataset.pyramid().calibration(),
            &path,
        )?;
        let _ = self.task.events.send(Event::Step {
            index: self.task.index,
            label: Stage::SuperResolutionCompose(name.to_string()),
        });
        let progress = &self.progress;
        run::localization_composition(request, self.task.cancel, &mut |event| {
            if let RunEvent::Progress { done, total, .. } = event
                && progress.hold()
            {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
        })
    }

    fn cluster(&mut self, id: ObjectSetId, spec: grana_object::ClusterSpec) -> Result<(), Fault> {
        let task = self.task;
        let name = self.name(id);
        let Some(object) = self.scene.objects.get(id) else {
            return Err(Fault::LeftScene {
                name: name.to_string(),
            });
        };
        let grouped = object
            .localization()
            .is_none_or(|source| !source.clustered());
        let filter = object
            .localization()
            .map_or(grana_object::LocalizationFilter::NONE, |source| {
                source.spec().filter()
            });
        let revision = object.revision();
        let window = run::LocalizationWindow::of(object, [0, self.scene.frame_count() - 1])?;
        if window.is_empty() {
            return Err(Fault::LocalizationNoFrames);
        }
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Clustering(name.to_string()),
        });
        let progress = &self.progress;
        let mut found = None;
        let mut failure = None;
        let mut sink = |event: RunEvent| match event {
            RunEvent::LocalizationClusters { clusters, .. } => found = Some(clusters),
            RunEvent::Failed(detail) => failure = Some(detail),
            RunEvent::Progress { done, total, .. } if progress.hold() => {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
            _ => {}
        };
        crate::run::localization_cluster(
            crate::run::LocalizationClusterRequest::new(
                id, revision, window, spec, filter, grouped,
            ),
            task.cancel,
            &mut sink,
        )?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        if let Some(fault) = failure {
            return Err(fault);
        }
        let clusters = found.ok_or_else(|| Fault::MoleculeNone {
            name: name.to_string(),
        })?;
        self.scene
            .install_molecules(id, clusters.groups(), clusters.times())
            .map_err(|error| Fault::external(error.to_string()))
            .map(|_| ())
    }

    fn refilter(&mut self, id: ObjectSetId) -> Result<(), Fault> {
        let name = self.name(id);
        let _ = self.task.events.send(Event::Step {
            index: self.task.index,
            label: Stage::Filtering(name.to_string()),
        });
        self.scene
            .refresh_filtered(id)
            .map_err(|error| Fault::external(error.to_string()))?;
        self.scene.clear_tracks(id);
        self.track(id)
    }

    fn transform(
        &mut self,
        id: ObjectSetId,
        source: ObjectSetId,
        pinned: &grana_plugin_api::Pinned,
        params: &[f32],
    ) -> Result<(), Fault> {
        let spots = self.scene.transform_spots(source)?;
        let runtime = grana_plugin_api::installed()
            .ok_or_else(|| Fault::external("the plugin runtime is not installed".to_string()))?;
        let moved = runtime
            .transform(pinned, &spots, params)
            .map_err(|error| Fault::external(error.to_string()))?;
        self.scene.apply_transform(id, &moved)?;
        self.scene.apply_curation(id)?;
        Ok(())
    }

    fn copy(&mut self, id: ObjectSetId, source: ObjectSetId) -> Result<(), Fault> {
        let mut frames = Vec::new();
        for time in 0..self.scene.frame_count() {
            frames.push(match self.scene.objects.get(source) {
                Some(set) => set.frame_shared(time)?,
                None => None,
            });
        }
        for (time, frame) in frames.into_iter().enumerate() {
            if let Some(frame) = frame {
                self.scene.install_shared(id, time as u32, frame)?;
            }
        }
        self.scene.apply_curation(id)?;
        Ok(())
    }

    fn merge(&mut self, id: ObjectSetId, part: ObjectSetId) -> Result<(), Fault> {
        self.scene.merge_objects(part, id)?;
        self.scene.apply_curation(id)?;
        Ok(())
    }

    fn edit(&mut self, id: ObjectSetId) -> Result<(), Fault> {
        let name = self.name(id);
        let _ = self.task.events.send(Event::Step {
            index: self.task.index,
            label: Stage::Editing(name.to_string()),
        });
        let (source, provenance, voxel, channel) = self
            .scene
            .objects
            .get(id)
            .and_then(|object| {
                object.provenance().source().map(|source| {
                    (
                        source,
                        object.provenance().clone(),
                        object.voxel(),
                        object.channel(),
                    )
                })
            })
            .ok_or_else(|| Fault::NoEdits {
                name: name.to_string(),
            })?;
        let objects = self
            .scene
            .objects
            .get(source)
            .map(|object| object.source())
            .ok_or_else(|| Fault::LeftScene {
                name: name.to_string(),
            })?;
        let ids = self
            .scene
            .objects
            .get(id)
            .map(|set| set.id_source())
            .ok_or_else(|| Fault::LeftScene {
                name: name.to_string(),
            })?;
        let edited = match &provenance {
            grana_scene::Provenance::Edited { edits, .. } => {
                crate::run::edit(&objects, edits, voxel, Some(self.store), &ids)?
            }
            grana_scene::Provenance::Masked { strokes, .. } => {
                let request = crate::run::MaskRequest {
                    channel,
                    strokes,
                    drifts: self.scene.drifts(),
                };
                crate::run::mask(&self.channels, &objects, voxel, &request)?
            }
            _ => {
                return Err(Fault::NoEdits {
                    name: name.to_string(),
                });
            }
        };
        for (time, frame) in edited {
            match frame {
                Some(frame) => {
                    self.scene.install_shared(id, time, frame)?;
                }
                None => {
                    self.scene.install_optional(id, time, None)?;
                }
            }
        }
        self.scene.clear_tracks(id);
        self.track(id)
    }

    fn name(&self, id: ObjectSetId) -> String {
        self.scene
            .objects
            .get(id)
            .map_or_else(String::new, |set| set.name().to_string())
    }

    fn track(&mut self, id: ObjectSetId) -> Result<(), Fault> {
        let Some(object) = self.scene.objects.get(id) else {
            return Ok(());
        };
        let name = object.name().to_string();
        if self.scene.frame_count() < 2 || !object.kind().trackable() || object.detected() == 0 {
            return Ok(());
        }
        let params = object
            .track_style()
            .expect("a trackable object carries track parameters")
            .params();
        let mut detections = vec![Vec::new(); self.scene.frame_count() as usize];
        for item in object.frames() {
            let (time, frame) = item?;
            detections[time as usize] = frame.detections();
        }
        let frame_interval = self.scene.dataset.frame_interval();
        let spacing = self.scene.dataset.spacing();
        let task = self.task;
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Tracking(name.to_string()),
        });
        let mut tracks = None;
        let mut sink = |event: RunEvent| {
            if let RunEvent::Tracks(set) = event {
                tracks = Some(set);
            }
        };
        run::tracks(
            detections,
            params,
            spacing,
            frame_interval,
            task.cancel,
            &mut sink,
        );
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        if let Some(tracks) = tracks {
            self.scene.install_tracks(id, tracks)?;
        }
        Ok(())
    }

    fn relate(
        &mut self,
        source_id: ObjectSetId,
        target_id: ObjectSetId,
        shift: i32,
    ) -> Result<(), Fault> {
        let task = self.task;
        let source_name = self
            .scene
            .objects
            .get(source_id)
            .expect("the staged relation source exists")
            .name()
            .to_string();
        let target_name = self
            .scene
            .objects
            .get(target_id)
            .expect("the staged relation target exists")
            .name()
            .to_string();
        let source_frames = self
            .scene
            .objects
            .get(source_id)
            .expect("the staged relation source exists")
            .source();
        let target_frames = self
            .scene
            .objects
            .get(target_id)
            .expect("the staged relation target exists")
            .source();
        let gate = self.scene.relation_gate(source_id, target_id);
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Relating {
                source: source_name.to_string(),
                target: target_name.to_string(),
            },
        });
        let progress = &self.progress;
        let scene = &mut self.scene;
        let mut failure = None;
        let mut sink = |event: RunEvent| match event {
            RunEvent::Relation { time, frame } => {
                scene.install_relation(source_id, target_id, shift, time, frame);
            }
            RunEvent::Failed(detail) => failure = Some(detail),
            RunEvent::Progress { done, total, .. } if progress.hold() => {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
            _ => {}
        };
        run::relation(
            &source_frames,
            &target_frames,
            run::RelationRequest {
                shift,
                same: source_id == target_id,
                gate,
                workers: task.workers,
            },
            task.cancel,
            &mut sink,
        );
        if let Some(fault) = failure {
            return Err(fault);
        }
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        Ok(())
    }

    fn label(&mut self, set: ObjectSetId) -> Result<(), Fault> {
        let task = self.task;
        let dataset = self.dataset;
        let object = self.scene.objects.get(set).ok_or(Fault::SetLeft)?;
        let name = object.name().to_string();
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::LabelImage(name.to_string()),
        });
        if self.scene.dataset.origin() != grana_scene::Origin::Zarr {
            return Err(Fault::LabelLocal);
        }
        let frames = (0..self.scene.frame_count())
            .filter(|time| object.frame_stamp(*time).is_some())
            .collect::<Vec<_>>();
        let labels = frames
            .iter()
            .map(|time| object.object_count(*time))
            .max()
            .unwrap_or(0);
        if labels == 0 {
            return Err(Fault::LabelObjects { name });
        }
        if labels > u32::MAX as usize {
            return Err(Fault::LabelAddress { limit: u32::MAX });
        }
        let shapes = object.source();
        let levels =
            self.scene.dataset.pyramid().levels()[..self.scene.dataset.stored_levels()].to_vec();
        if levels.is_empty() {
            return Err(Fault::NoStoredLevel);
        }
        let labeling = Labeling::new(shapes, labels, levels, name.clone());
        let properties = labeling.properties();
        let cancel = task.cancel;
        let fill =
            |level: usize, time: u32, origin: [u32; 3], extent: [u32; 3], data: &mut [u32]| {
                if cancel.cancelled() {
                    return Err(Fault::Cancelled.to_string());
                }
                labeling
                    .fill(level, time, origin, extent, data)
                    .map_err(|fault| fault.to_string())
            };
        let events = task.events;
        let index = task.index;
        let mut progress = move |done: usize, total: usize| {
            let _ = events.send(Event::Progress { index, done, total });
        };
        let group = grana_format::zarr::group_path(Path::new(dataset.group()));
        let written = grana_format::zarr::write_group_labels(
            dataset.path(),
            &group,
            grana_format::zarr::LabelSpec {
                name: &slug(&name),
                frames: &frames,
                labels,
                color: object.color(),
                opacity: object.opacity(),
                properties: &properties,
                fill: &fill,
                cancel,
                progress: &mut progress,
            },
        )
        .map_err(|error| Fault::external(error.to_string()))?;
        self.scene.set_label_export(
            set,
            Some(grana_scene::LabelExport::new(
                written.path().display().to_string(),
                written.frames() as u32,
                written.labels() as u32,
            )),
        );
        Ok(())
    }

    fn colocalize(
        &mut self,
        pair: usize,
        mask: Option<ObjectSetId>,
        mask_radius: f32,
        filter: Option<MaskFilter>,
    ) -> Result<(), Fault> {
        let task = self.task;
        let coloc = task
            .protocol
            .coloc()
            .expect("a colocalization step names its spec");
        let spec = &coloc.pairs()[pair];
        let settings = coloc.settings();
        let pair = self.pairs[pair];
        self.scene.set_mask(mask);
        self.scene.set_mask_radius(mask_radius);
        self.scene.set_mask_filter(filter);
        self.scene.coloc.set_settings(settings);
        self.scene.coloc.set_pair(pair, self.scene.channels.len());
        let roi = match self.scene.mask {
            None => None,
            Some(mask) => {
                let object = self.scene.objects.get(mask);
                if !object.is_some_and(|set| set.detected() > 0) {
                    return Err(Fault::ObjectsNone {
                        name: object.map_or("the colocalization mask".to_string(), |set| {
                            set.name().to_string()
                        }),
                    });
                }
                self.scene
                    .mask_frames()
                    .map_err(|error| Fault::external(error.to_string()))?
            }
        };
        let region = self.scene.region;
        let mask_id = self.scene.mask.map(|mask| mask.raw());
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Colocalizing {
                first: spec.a().to_string(),
                second: spec.b().to_string(),
            },
        });
        let progress = &self.progress;
        let mut series: Option<Box<ColocSeries>> = None;
        let mut sink = |event: RunEvent| match event {
            RunEvent::Coloc { series: found, .. } => series = Some(found),
            RunEvent::Progress { done, total, .. } if progress.hold() => {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
            _ => {}
        };
        run::coloc(
            &self.channels,
            run::ColocRequest::new(
                pair,
                region,
                roi,
                mask_id,
                settings,
                self.scene.drifts().clone(),
                task.workers,
            ),
            task.cancel,
            &mut sink,
        )?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let series = series.ok_or_else(|| Fault::ColocNoResult {
            first: spec.a().to_string(),
            second: spec.b().to_string(),
        })?;
        self.scene.coloc.install(*series);
        self.scene
            .coloc
            .set_thresholds(grana_measure::ColocThresholds::new(
                spec.thresholds()[0],
                spec.thresholds()[1],
            ));
        Ok(())
    }
    fn object_coloc(&mut self, set: ObjectSetId, pair: ColocPair) -> Result<(), Fault> {
        let task = self.task;
        let name = self.name(set);
        if self
            .scene
            .objects
            .get(set)
            .is_none_or(|object| object.detected() == 0)
        {
            return Err(Fault::ObjectColocNone {
                name: name.to_string(),
            });
        }
        let source = self
            .scene
            .objects
            .get(set)
            .expect("the staged object set exists")
            .source();
        let region = self.scene.region;
        if region.enabled()
            && region
                .voxel_range(self.channels.pyramid().level(0))
                .is_none()
        {
            return Err(Fault::NoOverlap);
        }
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::ColocalizingObjects(name.to_string()),
        });
        let progress = &self.progress;
        let mut found: Option<Box<grana_measure::ObjectColoc>> = None;
        let mut failure = None;
        let mut sink = |event: RunEvent| match event {
            RunEvent::ObjectColoc { coloc } => found = Some(coloc),
            RunEvent::Failed(detail) => failure = Some(detail),
            RunEvent::Progress { done, total, .. } if progress.hold() => {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
            _ => {}
        };
        crate::run::object_coloc(
            &self.channels,
            crate::run::ObjectColocRequest::new(
                pair,
                region,
                source,
                self.scene.drifts().clone(),
                task.workers,
            ),
            task.cancel,
            &mut sink,
        )?;
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        if let Some(fault) = failure {
            return Err(fault);
        }
        let coloc = found.ok_or_else(|| Fault::ObjectColocNoResult {
            name: name.to_string(),
        })?;
        self.scene.install_object_coloc(set, *coloc);
        Ok(())
    }
}

fn arrive(
    scene: &mut Scene,
    id: ObjectSetId,
    progress: &Progress<'_>,
    extra: &mut dyn FnMut(RunEvent),
    run: impl FnOnce(&mut dyn FnMut(RunEvent)) -> Result<(), Fault>,
) -> Result<(), Fault> {
    let mut failure = None;
    let outcome = {
        let mut sink = |event: RunEvent| match event {
            RunEvent::Frame { time, frame } => {
                if failure.is_none()
                    && let Err(fault) = scene.install_shared(id, time, Arc::new(frame))
                {
                    failure = Some(fault);
                }
            }
            RunEvent::Progress { done, total, .. } if progress.hold() => {
                let _ = progress.events.send(Event::Progress {
                    index: progress.index,
                    done,
                    total,
                });
            }
            RunEvent::Progress { .. } => {}
            RunEvent::Failed(detail) => failure = Some(detail),
            other => extra(other),
        };
        run(&mut sink)
    };
    match outcome {
        Ok(()) => failure.map_or(Ok(()), Err),
        Err(fault) => Err(fault),
    }
}

struct ViewCapture<'a> {
    capture: &'a dyn Capture,
    render: &'a Channels,
    scene: &'a Scene,
    spec: &'a SnapshotSpec,
    cancel: &'a Cancel,
    folder: &'a Path,
}

impl ViewCapture<'_> {
    fn view(&self, view: ViewState, stem: &str) -> Result<(), Fault> {
        let still_size = self.spec.size_for(Some(view.export));
        let film_size = self.spec.film_size_for(Some(view.export));
        let still = CaptureRequest {
            view: view.clone(),
            size: still_size,
            transparent: self.spec.transparent(),
            kind: CaptureKind::Still {
                time: self.scene.time(),
            },
        };
        self.capture.capture(
            self.render,
            self.scene,
            &still,
            self.cancel,
            &self.folder.join(format!("snapshot{stem}.png")),
        )?;
        if self.spec.movies() {
            let film = CaptureRequest {
                view: view.clone(),
                size: film_size,
                transparent: self.spec.transparent(),
                kind: CaptureKind::Movie,
            };
            self.capture.capture(
                self.render,
                self.scene,
                &film,
                self.cancel,
                &self.folder.join(movie_name(stem, self.spec.transparent())),
            )?;
        }
        if self.spec.sequences() {
            let frames = CaptureRequest {
                view,
                size: still_size,
                transparent: self.spec.transparent(),
                kind: CaptureKind::Sequence,
            };
            self.capture.capture(
                self.render,
                self.scene,
                &frames,
                self.cancel,
                &self.folder.join(format!("sequence{stem}")),
            )?;
        }
        Ok(())
    }
}

fn movie_name(stem: &str, transparent: bool) -> String {
    let format = grana_video::Format::of(transparent);
    format!("movie{stem}.{}", format.extension())
}

fn capture_stems(protocol: &Protocol) -> Vec<String> {
    let Some(snapshot) = protocol.snapshot() else {
        return Vec::new();
    };
    if snapshot.views().is_empty() {
        return vec![String::new()];
    }
    snapshot
        .views()
        .iter()
        .enumerate()
        .map(|(index, name)| format!("-{:02}-{}", index + 1, slug(name)))
        .collect()
}

pub(super) fn capture_files(
    protocol: &Protocol,
    prefix: &str,
    extension: Option<&str>,
) -> Vec<String> {
    capture_stems(protocol)
        .into_iter()
        .map(|stem| match extension {
            Some(extension) => format!("{prefix}{stem}.{extension}"),
            None => format!("{prefix}{stem}"),
        })
        .collect()
}

pub(super) fn artifacts(
    protocol: &Protocol,
    name: &str,
    project: bool,
    channels: bool,
) -> Vec<String> {
    let mut artifacts = protocol
        .sets()
        .iter()
        .flat_map(|set| vec![format!("{}-{}.csv", set.key(), set.group().key())])
        .collect::<Vec<_>>();
    for set in protocol.sets() {
        if set.source().molecules().is_some() {
            artifacts.push(format!("{}-superres.ome.tif", set.key()));
        }
    }
    if protocol.composition().is_some() {
        artifacts.push(grana_protocol::CompositionSpec::FILE.to_string());
    }
    for (index, annotation) in protocol.annotations().iter().enumerate() {
        if annotation.profile().is_some() {
            let stem = format!("profile-{index:02}-{}", slug(annotation.name()));
            artifacts.push(format!("{stem}.csv"));
            artifacts.push(format!("{stem}.svg"));
        }
    }
    if channels {
        artifacts.push(format!("{}.ome.zarr", slug(name)));
    }
    if let Some(snapshot) = protocol.snapshot() {
        artifacts.extend(capture_files(protocol, "snapshot", Some("png")));
        if snapshot.movies() {
            let format = grana_video::Format::of(snapshot.transparent());
            artifacts.extend(capture_files(protocol, "movie", Some(format.extension())));
        }
        if snapshot.sequences() {
            artifacts.extend(capture_files(protocol, "sequence", None));
        }
    }
    if project {
        artifacts.push(format!("{}.grana", slug(name)));
    }
    artifacts
}

fn dataset_of(format: Option<Format>, name: &str, pyramid: &Pyramid) -> Dataset {
    let pyramid = pyramid.clone();
    match format {
        Some(Format::Zarr) => Dataset::zarr(name, pyramid),
        Some(Format::Tiff) => Dataset::tiff(name, pyramid),
        Some(Format::Bdv) => Dataset::bdv(name, pyramid),
        Some(Format::Czi) => Dataset::czi(name, pyramid),
        Some(Format::Nd2) => Dataset::nd2(name, pyramid),
        Some(Format::Lif) => Dataset::lif(name, pyramid),
        Some(Format::Mrc) => Dataset::mrc(name, pyramid),
        Some(Format::Ims) => Dataset::ims(name, pyramid),
        Some(Format::Readout) => Dataset::readout(name, pyramid),
        None => Dataset::synthetic(name, pyramid),
    }
}

fn view_state(view: Option<&ViewSpec>, scene: &Scene) -> ViewState {
    let duration = (scene.frame_count() as f32 * scene.dataset.frame_interval())
        .clamp(1.0, Timeline::MAX_DURATION);
    let fitted = || Timeline::new(30, duration);
    match view {
        Some(view) => ViewState {
            camera: view.camera(),
            timeline: view.timeline().unwrap_or_else(fitted),
            export: view.export().unwrap_or(Export::NATIVE),
        },
        None => {
            let mut camera = Camera::new(35.0);
            camera.fit(scene.dataset.world_size(), 1.6);
            ViewState {
                camera: camera.state(),
                timeline: fitted(),
                export: Export::NATIVE,
            }
        }
    }
}

pub(super) fn language() -> grana_i18n::Language {
    grana_i18n::Language::from_environment().unwrap_or_else(grana_i18n::Language::system)
}

fn colocalization(
    result: &grana_scene::ColocResult,
    x: &str,
    y: &str,
    tints: [[f32; 3]; 2],
    name: &str,
    language: grana_i18n::Language,
) -> grana_chart::Page {
    let series = result.series();
    let thresholds = result.thresholds();
    let statistics = result.statistics();
    let manders = statistics.manders();
    let caption = format!(
        "Pearson {} · Overlap {} · M1 {} · M2 {} · p {}",
        number(statistics.pearson()),
        number(statistics.overlap()),
        number(manders[0]),
        number(manders[1]),
        statistics.significance().map_or_else(
            || "\u{2014}".to_string(),
            |significance| format!("{:.4}", significance.p())
        ),
    );
    let heading = grana_chart::Heading::new(
        grana_i18n::coloc::joint_histogram(language),
        format!("Y: {y}"),
        format!("X: {x}"),
    )
    .with_summary(format!("{name} · {caption}"))
    .with_language(language);
    grana_chart::Page::Joint(Box::new(grana_chart::Joint::total(
        heading,
        series,
        tints,
        [thresholds.a(), thresholds.b()],
    )))
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "\u{2014}".to_string(), |value| format!("{value:.3}"))
}

fn write(path: &Path, text: &str) -> Result<(), Fault> {
    grana_file::write(path, text.as_bytes()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

fn stream(path: &Path, table: &grana_measure::Table, rows: &[u32]) -> Result<(), Fault> {
    let fault = |error: std::io::Error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    };
    let mut writer = std::io::BufWriter::new(std::fs::File::create(path).map_err(fault)?);
    table
        .write_csv_rows(&mut writer, rows, &mut |_, _| {})
        .map_err(fault)?;
    std::io::Write::flush(&mut writer).map_err(fault)
}
