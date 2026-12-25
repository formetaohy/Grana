use std::path::Path;
use std::sync::Arc;

use grana_analysis::localization::LocalizationSource;
use grana_base::exec::Cancel;
use grana_core::Pyramid;
use grana_display::Camera;
use grana_geometry::export::Format as MeshFormat;
use grana_image::{Format, Image, Source};
use grana_project::{
    Export, LocalizationRecord, NamedView, Project, Source as ProjectSource, ViewState,
};
use grana_scene::animation::{Animations, Timeline};
use grana_scene::{Dataset, Measure, ObjectKind, ObjectSetId, Scene, slug};
use grana_store::SPILL_BUDGET;
use grana_store::SpillStore;

use crate::stage::Stage;
use grana_base::fault::Fault;

use crate::capture::{Capture, CaptureRequest, Kind as CaptureKind};
use crate::channels::Channels;
use crate::event::Event as RunEvent;
use crate::mesh::{self, Export as MeshExport};
use crate::replay::{Applied, Env, Next, Replay, ReplayError};
use crate::run;
use grana_protocol::{Protocol, SnapshotSpec, ViewSpec};
use serde::{Deserialize, Serialize};

use super::channel;
use super::distance;
use super::profile;
use super::resume::{DatasetResult, artifact_of, build, label_of};
use super::sholl;
use super::stage;
use super::step;
use super::{DatasetEntry, DecodeStats, Event, RESULT, Task};

pub(super) struct Report {
    pub(super) objects: usize,
    pub(super) detail: String,
    pub(super) quality: Vec<grana_report::Quality>,
    pub(super) voxel: [f32; 3],
    pub(super) calibration: grana_core::Calibration,
    pub(super) decode: DecodeStats,
    pub(super) resumed: usize,
    pub(super) steps: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MeasureSummary {
    objects: usize,
    detail: String,
    quality: Vec<grana_report::Quality>,
    voxel: [f32; 3],
    calibration: String,
    figure_plot: bool,
}

struct Segment {
    reader: Arc<Image>,
    scene: Scene,
    channels: Arc<Channels>,
    measure: Measure,
    sets: Vec<ObjectSetId>,
    localizations: Vec<ObjectSetId>,
    localization_records: Vec<LocalizationRecord>,
    decode_before: Option<grana_format::zarr::Decode>,
    resumed: usize,
}

pub(super) fn analyse(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    output: &Path,
    resume: bool,
) -> Result<Report, Fault> {
    let mut stages = stage::Stages::open(output, dataset, task, resume)?;
    let folder = output.join(dataset.folder());
    let work = stages.work().to_path_buf();
    if stages.contains(stage::EXPORT) {
        let mut record = super::resume::read(&work).ok_or_else(|| {
            Fault::external("the export checkpoint holds no result record".to_string())
        })?;
        record.relocate_labels(&work, &folder);
        let text = toml::to_string(&record).map_err(|error| Fault::Serialize {
            detail: error.to_string(),
        })?;
        write(&work.join(RESULT), &text)?;
        let calibration =
            grana_format::archive::calibration_of(record.calibration()).ok_or_else(|| {
                Fault::external(format!(
                    "the export checkpoint names the unknown calibration {}",
                    record.calibration()
                ))
            })?;
        let report = Report {
            objects: record.objects(),
            detail: record.detail().to_string(),
            quality: record.quality().to_vec(),
            voxel: record.voxel(),
            calibration,
            decode: DecodeStats::default(),
            resumed: 3,
            steps: 0,
        };
        publish(&folder, &work)?;
        stages.complete()?;
        return Ok(report);
    }
    let mut resumed = 0usize;
    let mut steps = 0usize;
    let mut segment = if stages.contains(stage::SEGMENT) {
        resumed += 1;
        restore_segment(task, dataset, &stages)?
    } else {
        let segment = run_segment(task, dataset, &mut stages)?;
        steps += segment.resumed;
        segment
    };
    let summary = if stages.contains(stage::MEASURE) {
        resumed += 1;
        read_measure(&stages)?
    } else {
        let summary = measure_stage(task, dataset, &mut segment, &work, stages.directory())?;
        let mut files = stage::files_under(&work)?;
        files.push(stages.directory().join(stage::MEASURE_FILE));
        files.push(stages.directory().join(stage::PAGES_FILE));
        stages.record(stage::MEASURE, &files)?;
        summary
    };
    let mut report = export_stage(
        task,
        dataset,
        &mut segment,
        &summary,
        &work,
        stages.directory(),
    )?;
    let result_path = work.join(RESULT);
    let mut record = super::resume::read(&work).ok_or_else(|| {
        Fault::external("the export checkpoint holds no result record".to_string())
    })?;
    record.relocate_labels(&work, &folder);
    let text = toml::to_string(&record).map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    write(&result_path, &text)?;
    let files = stage::files_under(&work)?;
    stages.record(stage::EXPORT, &files)?;
    publish(&folder, &work)?;
    stages.complete()?;
    report.resumed = resumed;
    report.steps = steps;
    Ok(report)
}

fn publish(folder: &Path, work: &Path) -> Result<(), Fault> {
    if let Some(parent) = folder.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| Fault::Create {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    let atomic =
        grana_file::Atomic::adopt_directory(folder, work).map_err(|error| Fault::Create {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
    atomic.commit().map_err(|error| Fault::Write {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })
}

fn read_measure(stages: &stage::Stages) -> Result<MeasureSummary, Fault> {
    let path = stages.directory().join(stage::MEASURE_FILE);
    let text = std::fs::read_to_string(&path).map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    toml::from_str(&text)
        .map_err(|error| Fault::external(format!("failed to parse {}: {error}", path.display())))
}

fn open_reader(
    dataset: &DatasetEntry,
    spacing: Option<grana_core::Spacing>,
    time_pages: bool,
    channels: Option<&[String]>,
) -> Result<(Arc<Image>, Source), Fault> {
    let path = dataset.image_path();
    let scene = dataset.image_scene();
    let selection = dataset.selection().clone();
    let source = match path.to_str() {
        Some(location) if grana_image::is_remote(location) => {
            let group = match dataset.image_group() {
                Some(group) => Some(group.to_string()),
                None => grana_image::remote_series_group(location, scene).map_err(|error| {
                    Fault::Read {
                        path: location.to_string(),
                        detail: error.to_string(),
                    }
                })?,
            };
            match group {
                Some(group) => Source::remote_group(location.to_string(), scene, group),
                None => Source::remote_series(location.to_string(), scene),
            }
            .with_selection(selection)
            .with_spacing(spacing)
        }
        _ => {
            let group = match dataset.image_group() {
                Some(group) => Some(group.to_string()),
                None => grana_image::series_group(path, scene).map_err(|error| Fault::Read {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?,
            };
            match group {
                Some(group) => Source::file_group(path.to_path_buf(), scene, group),
                None => Source::file_series(path.to_path_buf(), scene),
            }
            .with_selection(selection)
            .with_spacing(spacing)
        }
    };
    let source = source.with_time_pages(time_pages);
    let opened = match channels {
        Some(names) => Image::open_channels(&source, names),
        None => Image::open(&source),
    };
    let reader = Arc::new(opened.map_err(|error| Fault::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?);
    Ok((reader, source))
}

fn sampled_channels(task: &Task<'_>) -> Option<Vec<String>> {
    match task.project || task.channels {
        true => None,
        false => task.protocol.needed_channels(),
    }
}

fn project_source(
    dataset: &DatasetEntry,
    scene: &Scene,
    spacing: Option<[f32; 3]>,
    time_pages: bool,
) -> ProjectSource {
    let project_name = scene.dataset.name().to_string();
    match dataset.image_path().to_str() {
        Some(location) if grana_image::is_remote(location) => ProjectSource::Remote {
            name: project_name,
            url: location.to_string(),
            series: dataset.image_scene(),
            group: dataset.image_group().map(str::to_string),
            selection: dataset.selection().paths(),
            spacing,
        },
        _ => ProjectSource::File {
            name: project_name,
            path: dataset.image_path().to_path_buf(),
            series: dataset.image_scene(),
            group: dataset.image_group().map(str::to_string),
            selection: dataset.selection().paths(),
            spacing,
            time_pages,
        },
    }
}

fn protocol_sets(protocol: &Protocol, scene: &Scene) -> Result<Vec<ObjectSetId>, Fault> {
    protocol
        .sets()
        .iter()
        .map(|spec| {
            let key = grana_scene::ObjectSetKey::parse(spec.key()).ok_or_else(|| {
                Fault::external(format!(
                    "the protocol names an invalid object set key {}",
                    spec.key()
                ))
            })?;
            scene
                .objects
                .iter()
                .find(|set| set.key() == &key)
                .map(|set| set.id())
                .ok_or_else(|| {
                    Fault::external(format!(
                        "the segment checkpoint holds no object set {}",
                        spec.key()
                    ))
                })
        })
        .collect()
}

fn localization_sets(protocol: &Protocol, sets: &[ObjectSetId]) -> Vec<ObjectSetId> {
    protocol
        .sets()
        .iter()
        .zip(sets)
        .filter(|(spec, _)| {
            matches!(
                spec.source(),
                grana_protocol::SourceSpec::Localizations { .. }
                    | grana_protocol::SourceSpec::FrameLocalizations { .. }
            )
        })
        .map(|(_, set)| *set)
        .collect()
}

fn restore_segment(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    stages: &stage::Stages,
) -> Result<Segment, Fault> {
    let channels = sampled_channels(task);
    let (reader, _source) =
        open_reader(dataset, task.spacing, task.time_pages, channels.as_deref())?;
    let scene_name = reader.resolved_name().to_string();
    let mut scene = Scene::new(dataset_of(reader.format(), &scene_name, reader.pyramid()));
    let store =
        SpillStore::temporary(SPILL_BUDGET).map_err(|error| Fault::external(error.to_string()))?;
    let snapshot = stages.directory().join(stage::SEGMENT_FILE);
    let mut progress = |_: usize, _: usize| {};
    let project = Project::read(&snapshot, store, task.cancel, &mut progress).map_err(|error| {
        Fault::Read {
            path: snapshot.display().to_string(),
            detail: error.to_string(),
        }
    })?;
    project
        .matches(&scene.dataset, task.evidence.content)
        .map_err(|_| {
            Fault::external("the segment checkpoint belongs to another dataset".to_string())
        })?;
    scene
        .restore(project.scene)
        .map_err(|fault| Fault::external(fault.detail().to_string()))?;
    let mut measure = Measure::new();
    measure.restore(project.measure, &scene);
    measure.apply(&mut scene);
    let channels = Arc::new(Channels::analysis(Arc::clone(&reader), &scene));
    let sets = protocol_sets(task.protocol, &scene)?;
    let localizations = localization_sets(task.protocol, &sets);
    let decode_before = reader.decode();
    Ok(Segment {
        reader,
        scene,
        channels,
        measure,
        sets,
        localizations,
        localization_records: project.localizations,
        decode_before,
        resumed: 0,
    })
}

fn checkpoint_step(
    checkpoints: &mut bool,
    checkpointed: &mut crate::replay::Position,
    stages: &mut stage::Stages,
    scene: &Scene,
    replay: &Replay,
    localization_records: &[LocalizationRecord],
    localization_start: &mut usize,
) -> Result<(), Fault> {
    if !*checkpoints {
        return Ok(());
    }
    let now = replay.position();
    if now == *checkpointed {
        return Ok(());
    }
    if step::record(
        stages,
        scene,
        replay,
        *checkpointed,
        now,
        localization_records,
        localization_start,
    )? {
        *checkpointed = now;
    } else {
        *checkpoints = false;
    }
    Ok(())
}

fn run_segment(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    stages: &mut stage::Stages,
) -> Result<Segment, Fault> {
    task.protocol.check_plugins()?;
    let channels = sampled_channels(task);
    let (reader, source) =
        open_reader(dataset, task.spacing, task.time_pages, channels.as_deref())?;
    let decode_before = reader.decode();
    let store =
        SpillStore::temporary(SPILL_BUDGET).map_err(|error| Fault::external(error.to_string()))?;
    let scene_name = reader.resolved_name().to_string();
    let mut scene = Scene::new(dataset_of(reader.format(), &scene_name, reader.pyramid()));
    let mut replay = Replay::stage(task.protocol, &mut scene)?;
    scene.check_plugins()?;
    let sets = replay.sets().to_vec();
    let localizations = replay.localizations();
    let mut localization_records = Vec::new();
    let (restored, step_resumed) = step::restore(
        stages,
        &mut scene,
        Arc::clone(&store),
        task.cancel,
        replay.steps_len(),
        &mut localization_records,
    )?;
    replay.seek(restored);
    let mut checkpointed = restored;
    let mut checkpoints = task
        .protocol
        .sets()
        .iter()
        .any(|spec| spec.track().is_some())
        || replay.steps_len() > 2;
    let mut localization_start = localization_records.len();
    let mut channels = Arc::new(Channels::analysis(Arc::clone(&reader), &scene));
    let mut measure = Measure::new();
    let work = stages.work().to_path_buf();
    loop {
        if task.cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let env = Env {
            channels: &channels,
            store: &store,
            workers: task.workers,
            memory: task.memory,
            path: source.path(),
            group: source.group(),
            output: Some(&work),
        };
        let next = replay.next(&mut scene, &env);
        match next {
            Err(error) => return Err(error.into_fault()),
            Ok(Next::Continue) => {
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
            }
            Ok(Next::Drift) => {
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
                let _ = task.events.send(Event::Step {
                    index: task.index,
                    label: Stage::Aligning(reader.resolved_name().to_string()),
                });
            }
            Ok(Next::Register) => {
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
                let reference = scene.registration().reference();
                let label = scene.dataset.channels()[reference].name().to_string();
                let _ = task.events.send(Event::Step {
                    index: task.index,
                    label: Stage::Registering(label),
                });
                channels = Arc::new(Channels::analysis(Arc::clone(&reader), &scene));
            }
            Ok(Next::Work(work)) => {
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
                let _ = task.events.send(Event::Step {
                    index: task.index,
                    label: work.stage(),
                });
                let mut failure: Option<Fault> = None;
                let outcome = work.run(task.cancel, &mut |event| match event {
                    RunEvent::Progress { done, total, .. } => {
                        if !task.cancel.cancelled() {
                            let _ = task.events.send(Event::Progress {
                                index: task.index,
                                done,
                                total,
                            });
                        }
                    }
                    RunEvent::Failed(fault) => {
                        if failure.is_none() {
                            failure = Some(fault);
                        }
                    }
                    RunEvent::Done => {}
                    other => match work.apply(&mut scene, other) {
                        Ok(applied) => match applied {
                            Applied::Report { set, report, .. } => {
                                let layer = report.stack().count() as u32 / 2;
                                localization_records.push(LocalizationRecord::new(
                                    set.raw(),
                                    layer,
                                    *report,
                                ));
                            }
                            Applied::Drift { drift, .. } => {
                                if let Err(fault) = scene.set_drift(drift)
                                    && failure.is_none()
                                {
                                    failure = Some(fault);
                                }
                            }
                            Applied::Registration { registration, .. } => {
                                if let Err(fault) = scene.set_registration(registration)
                                    && failure.is_none()
                                {
                                    failure = Some(fault);
                                }
                            }
                            Applied::None
                            | Applied::Progress { .. }
                            | Applied::Stale
                            | Applied::Clusters { .. }
                            | Applied::Label { .. }
                            | Applied::Calibration { .. } => {}
                        },
                        Err(fault) => {
                            if failure.is_none() {
                                failure = Some(fault);
                            }
                        }
                    },
                });
                if task.cancel.cancelled() {
                    return Err(Fault::Cancelled);
                }
                if let Some(fault) = failure {
                    return Err(fault);
                }
                outcome?;
                replay
                    .complete(&mut scene, &work, Ok(()))
                    .map_err(ReplayError::into_fault)?;
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
            }
            Ok(Next::Present) => {
                checkpoint_step(
                    &mut checkpoints,
                    &mut checkpointed,
                    stages,
                    &scene,
                    &replay,
                    &localization_records,
                    &mut localization_start,
                )?;
                task.protocol
                    .present_measure(replay.sets(), &mut measure, &scene)?;
                measure.apply(&mut scene);
                replay.advance();
            }
            Ok(Next::Done) => break,
        }
    }
    scene.sync_masks();
    let snapshot = stages.directory().join(stage::SEGMENT_FILE);
    let project = Project::capture(
        &scene,
        &measure,
        project_source(
            dataset,
            &scene,
            task.spacing
                .map(|values| [values.x(), values.y(), values.z()]),
            task.time_pages,
        ),
        view_state(None, None, &scene)?,
        Vec::new(),
        Vec::new(),
        task.evidence.content,
    )
    .with_localizations(localization_records.clone());
    let mut progress = |_: usize, _: usize| {};
    project
        .write_checkpoint(&snapshot, task.cancel, &mut progress)
        .map_err(|error| Fault::Write {
            path: snapshot.display().to_string(),
            detail: error.to_string(),
        })?;
    stages.record(stage::SEGMENT, std::slice::from_ref(&snapshot))?;
    stages.forget_step_records()?;
    Ok(Segment {
        reader,
        scene,
        channels,
        measure,
        sets,
        localizations,
        localization_records,
        decode_before,
        resumed: step_resumed,
    })
}

fn measure_stage(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    segment: &mut Segment,
    work: &Path,
    checkpoint_dir: &Path,
) -> Result<MeasureSummary, Fault> {
    let Segment {
        reader: _,
        scene,
        channels,
        measure,
        sets,
        ..
    } = segment;
    let scene: &mut Scene = scene;
    let channels: &Arc<Channels> = channels;
    let measure: &Measure = measure;
    let sets: &[ObjectSetId] = sets;
    let name = dataset.title();
    let mut objects = 0usize;
    let mut detail = Vec::new();
    let mut quality = Vec::new();
    let mut pages = Vec::new();
    let mut figure_plot = false;
    let measured = measure.set();
    let figure_plot_panel = task.protocol.figure().is_some_and(|figure| {
        figure
            .panels
            .iter()
            .any(|panel| matches!(panel.kind, grana_figure::PanelKind::Plot))
    });
    let keys = grana_report::keys(
        &scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.name().to_string())
            .collect::<Vec<_>>(),
    );
    let specs = task.protocol.sets();
    let set_count = specs.len();
    let window = chunk_window(task, SET_CHUNK_BYTES);
    for chunk_start in (0..set_count).step_by(window) {
        let chunk_end = (chunk_start + window).min(set_count);
        for index in chunk_start..chunk_end {
            let spec = &specs[index];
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
            if spec
                .measure()
                .is_some_and(|measure| measure.scope() == grana_measure::Scope::Current)
                && !matches!(
                    spec.group(),
                    grana_measure::Group::Track | grana_measure::Group::Molecule
                )
            {
                let time = task
                    .protocol
                    .view()
                    .map_or(scene.time(), |view| view.time());
                rows.retain(|row| table.observation(*row as usize).time() == Some(time));
            }
            if let Some((column, descending)) = resolved.as_ref().and_then(|resolved| resolved.sort)
            {
                table.sort(&mut rows, column, descending);
            }
            let columns = match &resolved {
                Some(resolved) => (0..table.columns().len())
                    .filter(|column| resolved.shown.contains(column))
                    .collect::<Vec<_>>(),
                None => (0..table.columns().len()).collect(),
            };
            let file = format!("{}-{}.csv", spec.key(), spec.group().key());
            stream(&work.join(&file), &table, &rows, &columns)?;
            if measured == Some(sets[index]) {
                pages.extend(
                    MeasurePlot {
                        measure,
                        table: &table,
                        rows: &rows,
                        filters: resolved
                            .as_ref()
                            .map_or(&[][..], |resolved| resolved.filters.as_slice()),
                        key: spec.key(),
                        scene,
                        folder: work,
                        figure_panel: figure_plot_panel,
                    }
                    .write(&mut figure_plot)?,
                );
            }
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
        let _ = task.events.send(Event::Progress {
            index: task.index,
            done: chunk_end,
            total: set_count,
        });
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
            write(&work.join(&file), &export.text())?;
        }
    }
    if scene
        .annotations
        .iter()
        .any(|annotation| annotation.kind().tag() == grana_scene::AnnotationTag::Point)
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::MeasuringPoints(dataset.title()),
        });
        let table = crate::points::table(scene, channels, task.cancel)?;
        let rows = (0..table.rows() as u32).collect::<Vec<_>>();
        let columns = (0..table.columns().len()).collect::<Vec<_>>();
        stream(&work.join("points-objects.csv"), &table, &rows, &columns)?;
    }
    if scene
        .annotations
        .iter()
        .any(|annotation| annotation.profile().is_some() || annotation.kymograph().is_some())
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Profiles(dataset.title()),
        });
        pages.extend(profile::write(scene, work)?);
    }
    if scene
        .objects
        .iter()
        .any(|set| set.kind() == ObjectKind::Filaments && set.detected() > 0)
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Sholl(dataset.title()),
        });
        pages.extend(sholl::write(scene, work)?);
    }
    let morph_profiles = scene
        .profiles
        .entries()
        .enumerate()
        .filter_map(|(index, (_, profile))| {
            let set = scene.objects.get(profile.set())?;
            let stem = format!(
                "morph-{index:02}-{}-o{}",
                set.key().as_str(),
                profile.object().raw()
            );
            let title = format!("{} #{}", set.name(), profile.object().raw());
            Some((stem, title, profile.clone()))
        })
        .collect::<Vec<_>>();
    for (stem, title, profile) in &morph_profiles {
        write(
            &work.join(format!("{stem}.csv")),
            &crate::morph::csv_text(profile, scene.space()),
        )?;
        let page = crate::morph::page(profile, title, scene.space());
        grana_page::write_page(&page, &work.join(format!("{stem}.svg")))?;
        pages.push(page);
    }
    if !task.protocol.distance_profiles().is_empty()
        && scene.objects.iter().any(|set| {
            matches!(
                set.kind(),
                ObjectKind::Surfaces
                    | ObjectKind::Spots
                    | ObjectKind::Filaments
                    | ObjectKind::Cells
            ) && set.detected() > 0
                && (0..scene.frame_count()).any(|time| set.object_count(time) > 0)
        })
    {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::DistanceProfile(dataset.title()),
        });
        pages.extend(distance::write(
            scene,
            channels,
            work,
            task.cancel,
            task.protocol.distance_profiles(),
        )?);
    }
    if task.protocol.coloc().is_some() {
        let channel_names = scene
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
                slug(&channel_names[pair.a()]),
                slug(&channel_names[pair.b()])
            );
            write(
                &work.join(format!("{stem}.csv")),
                &result.series().csv(result.thresholds()),
            )?;
            let page = colocalization(
                result,
                &channel_names[pair.a()],
                &channel_names[pair.b()],
                [tints[pair.a()], tints[pair.b()]],
                &name,
            );
            grana_page::write_page(&page, &work.join(format!("{stem}.svg")))?;
            pages.push(page);
        }
    }
    let records = pages
        .iter()
        .map(grana_page::Recorded::of)
        .collect::<Vec<_>>();
    let pages_text = grana_page::Recorded::encode(&records)?;
    write(&checkpoint_dir.join(stage::PAGES_FILE), &pages_text)?;
    let summary = MeasureSummary {
        objects,
        detail: detail.join("; "),
        quality,
        voxel: scene.dataset.voxel_size().to_array(),
        calibration: grana_format::archive::calibration_name(scene.dataset.pyramid().calibration())
            .to_string(),
        figure_plot,
    };
    let text = toml::to_string(&summary).map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    write(&checkpoint_dir.join(stage::MEASURE_FILE), &text)?;
    Ok(summary)
}

fn export_stage(
    task: &Task<'_>,
    dataset: &DatasetEntry,
    segment: &mut Segment,
    summary: &MeasureSummary,
    work: &Path,
    checkpoint_dir: &Path,
) -> Result<Report, Fault> {
    let Segment {
        reader,
        scene,
        channels,
        measure,
        sets,
        localizations,
        localization_records,
        decode_before,
        resumed: _,
    } = segment;
    let reader: &Arc<Image> = reader;
    let scene: &mut Scene = scene;
    let channels: &Arc<Channels> = channels;
    let measure: &Measure = measure;
    let sets: &[ObjectSetId] = sets;
    let localizations: &[ObjectSetId] = localizations;
    let pages_path = checkpoint_dir.join(stage::PAGES_FILE);
    let pages_text = std::fs::read_to_string(&pages_path).map_err(|error| Fault::Read {
        path: pages_path.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut recorded = grana_page::Recorded::decode(&pages_text)?;
    let name = dataset.title();
    if let Some(composition) = task.protocol.composition() {
        compose(task, scene, sets, work, composition)?;
    }
    for set in localizations.iter().copied() {
        superres_artifact(task, scene, set, work)?;
    }
    if task.channels {
        channel::write(task, scene, channels, work)?;
    }
    let spatial_sets = task
        .protocol
        .sets()
        .iter()
        .enumerate()
        .filter(|(_, spec)| spec.spatial())
        .map(|(index, _)| sets[index])
        .collect::<Vec<_>>();
    if !spatial_sets.is_empty() {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::SpatialData(reader.name().to_string()),
        });
        let prepared = crate::SpatialExport::prepare(scene, Arc::clone(channels), &spatial_sets)?;
        let path = work.join(format!("{}.spatialdata.zarr", slug(&name)));
        let mut progress = |done: usize, total: usize| {
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        };
        prepared.write(&path, task.cancel, &mut progress)?;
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
        let mut tasks = Vec::new();
        for (index, spec) in task.protocol.sets().iter().enumerate() {
            let stem = format!("{}-{}", slug(&name), spec.key());
            for time in 0..scene.frame_count() {
                for format in spec.meshes() {
                    let file = match format {
                        MeshFormat::Stl => format!("{stem}-t{time:04}"),
                        format => format!("{stem}-t{time:04}.{}", format.extension()),
                    };
                    tasks.push((index, time, *format, work.join(&file)));
                }
            }
        }
        let total = tasks.len();
        let window = chunk_window(task, EXPORT_CHUNK_BYTES);
        let mut done = 0usize;
        for chunk in tasks.chunks(window) {
            for (index, time, format, path) in chunk {
                match mesh::write(scene, sets[*index], *time, *format, path)? {
                    MeshExport::Written | MeshExport::Empty => {}
                }
            }
            done += chunk.len();
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        }
    }
    write_track_exports(
        scene,
        sets,
        task.protocol,
        work,
        dataset.image_path(),
        task.cancel,
    )?;
    write_swc_exports(scene, sets, task.protocol, work, task.cancel)?;
    let mut labels = Vec::new();
    let label_sets = scene
        .objects
        .iter()
        .filter(|set| set.label_export().is_some())
        .collect::<Vec<_>>();
    let window = chunk_window(task, EXPORT_CHUNK_BYTES);
    let mut done = 0usize;
    for chunk in label_sets.chunks(window) {
        for set in chunk {
            if let Some(export) = set.label_export() {
                labels.push(label_of(Path::new(export.path()), task.cancel)?);
            }
        }
        done += chunk.len();
        let _ = task.events.send(Event::Progress {
            index: task.index,
            done,
            total: label_sets.len(),
        });
    }
    let decode = match (decode_before.as_ref(), reader.decode()) {
        (Some(before), Some(after)) => {
            let decoded = after.decoded_bytes().saturating_sub(before.decoded_bytes());
            let requested = after
                .requested_bytes()
                .saturating_sub(before.requested_bytes());
            DecodeStats {
                decoded_bytes: decoded,
                requested_bytes: requested,
                blocks: after.blocks().saturating_sub(before.blocks()),
                amplification: if requested > 0 {
                    decoded as f32 / requested as f32
                } else {
                    0.0
                },
            }
        }
        _ => DecodeStats::default(),
    };
    let animation = task.protocol.selected_timeline();
    let figure = task
        .protocol
        .figure()
        .filter(|figure| !figure.panels.is_empty())
        .cloned();
    let panel_size = figure.as_ref().map(grana_figure::panel_size);
    let mut figure_views = Vec::new();
    let mut figure_legends = Vec::new();
    let figure_plotted = summary.figure_plot;
    if let Some(spec) = task.protocol.snapshot() {
        let capture = task.capture.ok_or(Fault::NoRenderer)?;
        let render = Channels::render(Arc::clone(reader), scene);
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
            let view = view_state(task.protocol.view(), animation.as_ref(), scene)?;
            ViewCapture {
                capture,
                render: &render,
                scene,
                spec: &spec,
                cancel: task.cancel,
                folder: work,
            }
            .view(view, &stems[0])?;
        } else {
            let original = scene.presentation();
            for (view_name, stem) in spec.views().iter().zip(&stems) {
                let named = task
                    .protocol
                    .named_view(view_name)
                    .expect("a checked protocol names its views");
                let presentation = named
                    .presentation()
                    .presentation(scene)
                    .map_err(|error| Fault::external(error.to_string()))?;
                scene
                    .apply_presentation(&presentation)
                    .map_err(|fault| Fault::external(fault.detail().to_string()))?;
                let time = named.view().time().min(scene.frame_count() - 1);
                scene.set_time(time);
                let _ = task.events.send(Event::Step {
                    index: task.index,
                    label: Stage::View {
                        name: view_name.to_string(),
                        dataset: reader.name().to_string(),
                    },
                });
                let view = view_state(Some(named.view()), None, scene)?;
                let capture = ViewCapture {
                    capture,
                    render: &render,
                    scene,
                    spec: &spec,
                    cancel: task.cancel,
                    folder: work,
                };
                capture.view(view.clone(), stem)?;
                if let (Some(figure), Some(size)) = (figure.as_ref(), panel_size)
                    && figure.view_panels().any(|candidate| candidate == view_name)
                {
                    let file = format!("figure{stem}.png");
                    capture.panel(view.clone(), &file, size)?;
                    let mut camera = Camera::new(35.0);
                    camera.restore(view.camera);
                    let world_per_point = camera.world_per_point(size[1] as f32, camera.distance());
                    figure_views.push(super::figure::FigureView {
                        name: view_name.clone(),
                        file,
                        world_per_point,
                        physical: scene.space() == grana_core::Space::Physical,
                    });
                    grana_figure::merge_legends(&mut figure_legends, grana_figure::legends(scene)?);
                }
            }
            scene
                .apply_presentation(&original)
                .map_err(|fault| Fault::external(fault.detail().to_string()))?;
            scene.set_time(time.min(scene.frame_count() - 1));
        }
    }
    if let Some(figure) = figure.as_ref() {
        let has_views = figure.view_panels().next().is_some();
        if !has_views || !figure_views.is_empty() || figure_plotted {
            let capture = super::figure::Capture {
                views: figure_views,
                legends: figure_legends,
                plot: figure_plotted.then(|| super::figure::PLOT_CAPTURE.to_string()),
            };
            let text = toml::to_string(&capture).map_err(|error| Fault::Serialize {
                detail: error.to_string(),
            })?;
            write(&work.join(super::figure::CAPTURE), &text)?;
        }
    }
    if let Some(spec) = task.protocol.snapshot() {
        let plate = dataset.plate();
        for (index, stem) in capture_stems(task.protocol).iter().enumerate() {
            let file = work.join(format!("snapshot{stem}.png"));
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
    } else if dataset.well_key().is_some()
        && let Some(capture) = task.capture
    {
        let render = Channels::render(Arc::clone(reader), scene);
        let time = task
            .protocol
            .view()
            .map_or(scene.time(), |view| view.time());
        scene.set_time(time.min(scene.frame_count().saturating_sub(1)));
        let view = view_state(task.protocol.view(), None, scene)?;
        let request = CaptureRequest {
            view,
            size: super::REPORT_THUMB_SIZE,
            transparent: false,
            kind: CaptureKind::Still { time: scene.time() },
        };
        capture.capture(
            &render,
            scene,
            &request,
            task.cancel,
            &work.join(super::REPORT_THUMB),
        )?;
    }
    grana_page::Recorded::write(&work.join(super::PAGES), &recorded)?;
    if task.project {
        let _ = task.events.send(Event::Step {
            index: task.index,
            label: Stage::Project(reader.name().to_string()),
        });
        let time = task
            .protocol
            .view()
            .map_or(scene.time(), |view| view.time());
        scene.set_time(time.min(scene.frame_count().saturating_sub(1)));
        let fingerprint = channels
            .image()
            .fingerprint()
            .map_err(|error| Fault::external(error.to_string()))?;
        let views = task
            .protocol
            .views()
            .iter()
            .map(|named| {
                let presentation = named
                    .presentation()
                    .presentation(scene)
                    .map_err(|error| Fault::external(error.to_string()))?;
                Ok(NamedView::new(
                    named.name().to_string(),
                    view_state(Some(named.view()), None, scene)?,
                    named
                        .view()
                        .time()
                        .min(scene.frame_count().saturating_sub(1)),
                    presentation,
                ))
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let main_view = view_state(task.protocol.view(), animation.as_ref(), scene)?;
        let animations = match task.protocol.animation_library() {
            Some(library) => library.clamped(scene.frame_count()),
            None => Animations::new(main_view.timeline.clone().clamped(scene.frame_count())),
        };
        let project = Project::capture(
            scene,
            measure,
            project_source(
                dataset,
                scene,
                task.spacing
                    .map(|values| [values.x(), values.y(), values.z()]),
                task.time_pages,
            ),
            main_view,
            views,
            Vec::new(),
            fingerprint,
        )
        .with_animations(animations)
        .with_figure(task.protocol.figure().cloned().unwrap_or_default())
        .with_localizations(localization_records.clone());
        let file = format!("{}.grana", slug(&name));
        let mut progress = |done: usize, total: usize| {
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        };
        project
            .write(&work.join(&file), task.cancel, &mut progress)
            .map_err(|error| Fault::Write {
                path: work.join(&file).display().to_string(),
                detail: error.to_string(),
            })?;
    }
    let entries = dataset_artifacts(work, task.cancel)?;
    let record = toml::to_string(&DatasetResult {
        title: Some(dataset.title()),
        group: Some(dataset.group().to_string()),
        well: dataset.well_key().cloned(),
        protocol: task.digest,
        build: build(),
        content: task.evidence.content,
        bytes: task.evidence.bytes,
        artifacts: entries,
        labels: labels.clone(),
        objects: summary.objects,
        detail: summary.detail.clone(),
        quality: summary.quality.clone(),
        voxel: summary.voxel,
        calibration: summary.calibration.clone(),
    })
    .map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    write(&work.join(RESULT), &record)?;
    let calibration =
        grana_format::archive::calibration_of(&summary.calibration).ok_or_else(|| {
            Fault::external(format!(
                "the measure checkpoint names the unknown calibration {}",
                summary.calibration
            ))
        })?;
    Ok(Report {
        objects: summary.objects,
        detail: summary.detail.clone(),
        quality: summary.quality.clone(),
        voxel: summary.voxel,
        calibration,
        decode,
        resumed: 0,
        steps: 0,
    })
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

    fn panel(&self, view: ViewState, file: &str, size: [u32; 2]) -> Result<(), Fault> {
        let request = CaptureRequest {
            view,
            size,
            transparent: false,
            kind: CaptureKind::Panel {
                time: self.scene.time(),
            },
        };
        self.capture.capture(
            self.render,
            self.scene,
            &request,
            self.cancel,
            &self.folder.join(file),
        )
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

fn compose(
    task: &Task<'_>,
    scene: &Scene,
    sets: &[ObjectSetId],
    folder: &Path,
    composition: &grana_protocol::CompositionSpec,
) -> Result<(), Fault> {
    let mut sources = Vec::with_capacity(composition.sets().len());
    for key in composition.sets() {
        let index = task
            .protocol
            .sets()
            .iter()
            .position(|spec| spec.key() == key.as_str())
            .ok_or_else(|| Fault::CompositionMissing { key: key.clone() })?;
        let object = scene.objects.get(sets[index]).ok_or(Fault::SetLeft)?;
        let source = object
            .localization()
            .ok_or_else(|| Fault::CompositionTable { key: key.clone() })?;
        let spec = source.spec().fitted(scene.frame_count());
        sources.push(run::CompositionSource::new(
            run::LocalizationWindow::of(object, spec.frames())?,
            spec,
            object.color(),
        ));
    }
    let name = scene.dataset.name().to_string();
    let path = folder.join(grana_protocol::CompositionSpec::FILE);
    let request = run::LocalizationCompositionRequest::new(
        sources,
        &name,
        scene.dataset.pyramid().calibration(),
        &path,
    )?;
    let _ = task.events.send(Event::Step {
        index: task.index,
        label: Stage::SuperResolutionCompose(name),
    });
    run::localization_composition(request, task.cancel, &mut |event| {
        if let RunEvent::Progress { done, total, .. } = event
            && !task.cancel.cancelled()
        {
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        }
    })
}

fn superres_artifact(
    task: &Task<'_>,
    scene: &mut Scene,
    set: ObjectSetId,
    folder: &Path,
) -> Result<(), Fault> {
    let plan = run::render_plan(scene, set)?;
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let name = object.name().to_string();
    let key = object.key().as_str().to_string();
    let path = folder.join(format!("{key}-superres.ome.tif"));
    let _ = task.events.send(Event::Step {
        index: task.index,
        label: Stage::SuperResolutionRender(name),
    });
    let mut report_progress = |_: usize, _: usize| true;
    let exported = run::localization_table(
        scene,
        set,
        &plan,
        &folder.join(format!("{key}-localizations.hdf5")),
    )?;
    let quality = grana_analysis::localization::localization_report(
        &plan.window,
        plan.spec,
        plan.pixel,
        plan.grouped,
        None,
        &mut report_progress,
    )
    .map_err(Fault::external)?;
    if let Some(report) = quality {
        let first = plan.window.time(0) + 1;
        let last = plan.window.time(plan.window.len() - 1) + 1;
        let mut csv = String::from("metric,value\n");
        csv.push_str(&format!("localizations,{exported}\n"));
        csv.push_str(&format!("frame_start,{first}\nframe_end,{last}\n"));
        if let Some(nena) = report.nena() {
            csv.push_str(&format!("nena_precision_nm,{}\n", nena.precision()));
        }
        if let Some(frc) = report.frc().resolution() {
            csv.push_str(&format!("frc_resolution_nm,{frc}\n"));
        }
        write(
            &folder.join(format!("{key}-localization-quality.csv")),
            &csv,
        )?;
    }
    let request = run::LocalizationImageRequest::new(
        plan.window,
        plan.spec,
        plan.pixel,
        scene.dataset.pyramid().calibration(),
        object.name(),
        0,
        &path,
    )?;
    run::localization_image(request, task.cancel, &mut |event| {
        if let RunEvent::Progress { done, total, .. } = event
            && !task.cancel.cancelled()
        {
            let _ = task.events.send(Event::Progress {
                index: task.index,
                done,
                total,
            });
        }
    })?;
    Ok(())
}

fn dataset_artifacts(
    folder: &Path,
    cancel: &grana_base::exec::Cancel,
) -> Result<Vec<super::resume::Artifact>, Fault> {
    let read = std::fs::read_dir(folder).map_err(|error| Fault::Read {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut names = Vec::new();
    for entry in read {
        let entry = entry.map_err(|error| Fault::Read {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == super::RESULT {
            continue;
        }
        names.push(name);
    }
    names.sort();
    names
        .iter()
        .map(|name| artifact_of(folder, name, cancel))
        .collect()
}

fn dataset_of(format: Option<Format>, name: &str, pyramid: &Pyramid) -> Dataset {
    let pyramid = pyramid.clone();
    match format {
        Some(Format::Zarr) => Dataset::zarr(name, pyramid),
        Some(Format::Tiff) => Dataset::tiff(name, pyramid),
        Some(Format::Bdv) => Dataset::bdv(name, pyramid),
        Some(Format::Czi) => Dataset::czi(name, pyramid),
        Some(Format::Dicom) => Dataset::dicom(name, pyramid),
        Some(Format::Nd2) => Dataset::nd2(name, pyramid),
        Some(Format::Lif) => Dataset::lif(name, pyramid),
        Some(Format::Mrc) => Dataset::mrc(name, pyramid),
        Some(Format::Ims) => Dataset::ims(name, pyramid),
        Some(Format::Readout | Format::Sequence | Format::Png | Format::Bmp) => {
            Dataset::readout(name, pyramid)
        }
        None => Dataset::synthetic(name, pyramid),
    }
}

fn view_state(
    view: Option<&ViewSpec>,
    animation: Option<&Timeline>,
    scene: &Scene,
) -> Result<ViewState, Fault> {
    let duration = (scene.frame_count() as f32 * scene.dataset.frame_interval())
        .clamp(1.0, Timeline::MAX_DURATION);
    let fitted = || Timeline::new(30, duration);
    let frames = scene.frame_count();
    match view {
        Some(view) => Ok(ViewState {
            camera: view.camera(),
            timeline: animation
                .cloned()
                .or_else(|| view.timeline())
                .unwrap_or_else(fitted)
                .clamped(frames),
            export: view.export().unwrap_or(Export::NATIVE),
        }),
        None => {
            let mut camera = Camera::new(35.0);
            camera
                .fit(scene.dataset.world_size(), 1.6)
                .map_err(Fault::external)?;
            Ok(ViewState {
                camera: camera.state(),
                timeline: animation.cloned().unwrap_or_else(fitted).clamped(frames),
                export: Export::NATIVE,
            })
        }
    }
}

fn colocalization(
    result: &grana_scene::ColocResult,
    x: &str,
    y: &str,
    tints: [[f32; 3]; 2],
    name: &str,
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
        crate::copy::joint_histogram(),
        format!("Y: {y}"),
        format!("X: {x}"),
    )
    .with_summary(format!("{name} · {caption}"));
    grana_chart::Page::Joint(Box::new(grana_chart::Joint::total(
        heading,
        series,
        tints,
        series.unit_thresholds(thresholds),
    )))
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "\u{2014}".to_string(), |value| format!("{value:.3}"))
}

fn write_swc_exports(
    scene: &Scene,
    sets: &[ObjectSetId],
    protocol: &Protocol,
    folder: &Path,
    cancel: &grana_base::sync::Cancel,
) -> Result<(), Fault> {
    for (index, spec) in protocol.sets().iter().enumerate() {
        if !spec.export_swc() {
            continue;
        }
        let object = scene.objects.get(sets[index]).ok_or(Fault::SetLeft)?;
        let source = object.source();
        for time in 0..scene.frame_count() {
            if cancel.cancelled() {
                return Err(Fault::Cancelled);
            }
            let Some(frame) = source.frame(time)? else {
                continue;
            };
            let grana_scene::ObjectFrame::Filaments(filaments) = frame.as_ref() else {
                continue;
            };
            let mut kept = Vec::new();
            for (slot, skeleton) in filaments.skeletons().iter().enumerate() {
                if source.visible_object(time, slot)? {
                    kept.push(skeleton.clone());
                }
            }
            if kept.is_empty() {
                continue;
            }
            let path = folder.join(format!("{}-t{time:04}.swc", spec.key()));
            grana_interop::swc::write(&path, &kept)
                .map_err(|error| Fault::external(error.to_string()))?;
        }
    }
    Ok(())
}

fn write_track_exports(
    scene: &Scene,
    sets: &[ObjectSetId],
    protocol: &Protocol,
    folder: &Path,
    image: &Path,
    cancel: &grana_base::sync::Cancel,
) -> Result<(), Fault> {
    for (index, spec) in protocol.sets().iter().enumerate() {
        if spec.track_exports().is_empty() {
            continue;
        }
        let set = sets[index];
        let progress: &mut dyn FnMut(usize, usize) = &mut |_, _| {};
        for export in spec.track_exports() {
            match export.export() {
                grana_scene::TrackExport::Geff => {
                    let path = folder.join(format!("{}-geff", spec.key()));
                    let request = crate::interop::GeffRequest::new(scene, set, &path, Some(image))?;
                    request.write(cancel, progress, &path)?;
                }
                grana_scene::TrackExport::TrackMate => {
                    let path = folder.join(format!("{}-tracks.xml", spec.key()));
                    let request = crate::interop::TrackMateRequest::new(scene, set, &path)?;
                    request.write(cancel, progress, &path)?;
                }
                grana_scene::TrackExport::Ctc => {
                    let path = folder.join(format!("{}-ctc", spec.key()));
                    crate::interop::export_ctc(scene, set, &path, cancel)?;
                }
            }
        }
    }
    Ok(())
}

struct MeasurePlot<'a> {
    measure: &'a Measure,
    table: &'a grana_measure::Table,
    rows: &'a [u32],
    filters: &'a [grana_measure::Filter],
    key: &'a str,
    scene: &'a Scene,
    folder: &'a Path,
    figure_panel: bool,
}

impl MeasurePlot<'_> {
    fn write(self, figure_plot: &mut bool) -> Result<Vec<grana_chart::Page>, Fault> {
        let Self {
            measure,
            table,
            rows,
            filters,
            key,
            scene,
            folder,
            figure_panel,
        } = self;
        let Some(view) = measure.view().plot() else {
            return Ok(Vec::new());
        };
        let axes = measure.axes();
        if axes.iter().any(|axis| *axis >= table.columns().len()) {
            return Ok(Vec::new());
        }
        let mut admitted = vec![false; table.rows()];
        for row in rows {
            admitted[*row as usize] = true;
        }
        let mask = grana_measure::Mask::of(table.rows(), |row| admitted[row]);
        let (low, high) = scene.measure_bounds();
        let Some(window) = grana_measure::Window::new(low.to_array(), high.to_array()) else {
            return Ok(Vec::new());
        };
        let paired = measure.target().and_then(|target| {
            scene
                .table(
                    target,
                    grana_measure::Group::Object,
                    grana_measure::Aggregate::MEAN,
                )
                .ok()
        });
        let Some(plot) = table.plot(view, axes, &mask, window, paired.as_ref()) else {
            return Ok(Vec::new());
        };
        write(
            &folder.join(format!("{key}-{}.csv", view.name())),
            &plot.csv(),
        )?;
        let target = measure
            .target()
            .and_then(|id| scene.objects.get(id))
            .map(|set| set.name().to_string());
        let page = grana_chart::measure::page(
            &plot,
            table,
            filters,
            target.as_deref(),
            grana_chart::DistributionStyle::Box,
        );
        grana_page::write_page(&page, &folder.join(format!("{key}-{}.svg", view.name())))?;
        if figure_panel {
            grana_page::Recorded::write(
                &folder.join(super::figure::PLOT_CAPTURE),
                &[grana_page::Recorded::of(&page)],
            )?;
            *figure_plot = true;
        }
        Ok(vec![page])
    }
}

const SET_CHUNK_BYTES: u64 = 8 << 20;
const EXPORT_CHUNK_BYTES: u64 = 16 << 20;

fn chunk_window(task: &Task<'_>, unit: u64) -> usize {
    grana_analysis::Budget::with_limit(task.workers, task.memory).window(unit)
}

fn write(path: &Path, text: &str) -> Result<(), Fault> {
    grana_file::write(path, text.as_bytes()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

fn stream(
    path: &Path,
    table: &grana_measure::Table,
    rows: &[u32],
    columns: &[usize],
) -> Result<(), Fault> {
    let fault = |error: std::io::Error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    };
    let mut writer = std::io::BufWriter::new(std::fs::File::create(path).map_err(fault)?);
    table
        .write_csv_rows(&mut writer, rows, columns, &mut |_, _| {})
        .map_err(fault)?;
    std::io::Write::flush(&mut writer).map_err(fault)
}
