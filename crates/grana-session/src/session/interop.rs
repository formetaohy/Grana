use grana_i18n::task::Label;
use grana_i18n::what::What;
use grana_sync::Cancel;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_geometry::PackedMesh;
use grana_interop::geff;
use grana_interop::tracks::{self, Axes};
use grana_interop::{Detection, Edge, Lineage, Mesh, Objects, Related, Shape};
use grana_object::{LinkConfidence, TrackSet};
use grana_scene::{ObjectFrame, ObjectKind, Origin, Scene};

use super::export::Writer;
use super::*;
use crate::command::Action;

const DEFAULT_QUALITY: f32 = 0.0;

impl Session {
    pub fn import_tracks(&mut self, path: &Path) -> bool {
        if self.loading.is_some() {
            return false;
        }
        let file = path.display().to_string();
        let kind = match tracks::kind(path) {
            Ok(kind) => match kind {
                grana_interop::Kind::Points => ObjectKind::Spots,
                grana_interop::Kind::Surfaces => ObjectKind::Surfaces,
                grana_interop::Kind::Filaments => ObjectKind::Filaments,
            },
            Err(error) => {
                self.notices.say(Message::error(Notice::context(
                    What::Importing,
                    file,
                    Notice::fault(Fault::external(error.to_string())),
                )));
                return false;
            }
        };
        let related = match tracks::related_paths(path) {
            Ok(related) => related,
            Err(error) => {
                self.notices.say(Message::error(Notice::context(
                    What::Importing,
                    file,
                    Notice::fault(Fault::external(error.to_string())),
                )));
                return false;
            }
        };
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let set = scene.import_graph(&file, related, kind);
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub fn import_localizations(&mut self, path: &Path) -> bool {
        if self.loading.is_some() {
            return false;
        }
        if !path.is_file() || !grana_format::readout::localization::has_extension(path) {
            self.notices
                .say(Message::error(Notice::NotLocalizationTable(
                    path.display().to_string(),
                )));
            return false;
        }
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let set = scene.import_localizations(&path.display().to_string());
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub fn detect_localizations(&mut self) -> bool {
        if self.loading.is_some() {
            return false;
        }
        if !self.analysable() {
            return false;
        }
        let recording = self.begin_change(Edit::new(Action::AddObject));
        let Some(scene) = self.document.scene.as_mut() else {
            return false;
        };
        let channel = scene.selected;
        let set = scene.localize_frames(channel, grana_object::LocalizationParams::default());
        self.start_import(set);
        if let Some(recording) = recording {
            self.commit_edit(recording);
        }
        true
    }

    pub(crate) fn export_geff(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let image = self
            .source
            .as_ref()
            .and_then(|loader| loader.source().path().map(PathBuf::from));
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        let frames = visible_frames(object, 0..scene.frame_count())?;
        let tracks = object.tracks().map(|layer| layer.shared_set());
        let spacing = scene.dataset.spacing();
        let axes = Axes::new(
            [spacing.x(), spacing.y(), spacing.z()],
            scene.dataset.frame_interval(),
        );
        let voxel = scene.dataset.voxel_size().min_element();
        let request = GraphRequest {
            frames,
            kind: object.kind(),
            tracks,
            floor: (0.5 * voxel).max(1.0e-6),
            axes,
            channels: scene.dataset.channels().len(),
            related: related(scene, object, path, image.as_deref()),
            name: object.name().to_string(),
            path: path.to_path_buf(),
        };
        self.tasks.geff = Some(start_graph_export(request));
        Ok(())
    }

    pub(crate) fn export_trackmate(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        if object.kind() != ObjectKind::Spots {
            return Err(Fault::external(
                "only spots export to TrackMate".to_string(),
            ));
        }
        let frames = visible_frames(object, 0..scene.frame_count())?;
        let tracks = object.tracks().map(|layer| layer.shared_set());
        let spacing = scene.dataset.spacing();
        let axes = Axes::new(
            [spacing.x(), spacing.y(), spacing.z()],
            scene.dataset.frame_interval(),
        );
        let voxel = scene.dataset.voxel_size().min_element();
        let subject = object.name().to_string();
        let request = TrackMateRequest {
            frames,
            tracks,
            floor: (0.5 * voxel).max(1.0e-6),
            axes,
            name: subject.clone(),
            path: path.to_path_buf(),
        };
        self.tasks.file = Some((start_trackmate_export(request), subject));
        Ok(())
    }

    pub(crate) fn export_ctc(&mut self, set: ObjectSetId, path: &Path) -> Result<(), Fault> {
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        let tracks = object.tracks().ok_or(Fault::ObjectTracksMissing)?;
        grana_interop::ctc::write(path, tracks.set())
            .map_err(|error| Fault::external(error.to_string()))?;
        self.notices.say(Message::info(Notice::ExportedTracks(
            path.display().to_string(),
        )));
        Ok(())
    }

    pub(crate) fn export_localizations(
        &mut self,
        set: ObjectSetId,
        path: &Path,
    ) -> Result<(), Fault> {
        if self.writing() {
            return Err(Fault::ExportAlreadyRunning);
        }
        let scene = self.document.scene.as_ref().ok_or(Fault::DatasetNotOpen)?;
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        if object.kind() != ObjectKind::Spots {
            return Err(Fault::LocalizationSpotExport);
        }
        if !grana_format::readout::localization::is_picasso(path) {
            return Err(Fault::LocalizationExtension {
                path: path.display().to_string(),
            });
        }
        let extent = scene.dataset.extent();
        let level = scene.dataset.pyramid().level(0);
        let source = object.localization();
        let metadata = grana_format::readout::localization::Metadata::new(
            scene.frame_count(),
            source.map_or(extent.x(), grana_scene::LocalizationSource::width),
            source.map_or(extent.y(), grana_scene::LocalizationSource::height),
            source.map_or(
                scene.dataset.voxel_size().x * 1000.0,
                grana_scene::LocalizationSource::pixel,
            ),
            source.map_or(extent.z() > 1, grana_scene::LocalizationSource::volume),
            level.origin(),
        );
        let request = TableRequest {
            frames: visible_frames(object, 0..scene.frame_count())?,
            metadata,
            path: path.to_path_buf(),
        };
        self.tasks.localizations = Some(start_table_export(request));
        Ok(())
    }

    pub(super) fn finish_geff(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedGraph(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(detail),
            )),
        });
    }

    pub(super) fn finish_localizations(&mut self, outcome: Result<PathBuf, Fault>) {
        let subject = self.dataset_name();
        self.notices.say(match outcome {
            Ok(path) => Message::info(Notice::ExportedLocalizations(path.display().to_string())),
            Err(detail) => Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(detail),
            )),
        });
    }

    pub(super) fn choose_import_tracks(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::open_geff(self.language)),
            |session, path| {
                if let Some(path) = path {
                    session.import_tracks(&path);
                }
            },
        );
    }

    pub(super) fn choose_import_trackmate(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_trackmate(self.language)).filter(
                grana_i18n::dialog::filter_trackmate(self.language),
                &["xml"],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.import_tracks(&path);
                }
            },
        );
    }

    pub(super) fn choose_import_localizations(&mut self) {
        self.ask(
            Inquiry::choose(grana_i18n::dialog::open_localizations(self.language)).filter(
                grana_i18n::dialog::filter_localizations(self.language),
                &["csv", "tsv", "txt", "dat", "hdf5", "h5"],
            ),
            |session, path| {
                if let Some(path) = path {
                    session.import_localizations(&path);
                }
            },
        );
    }

    pub(super) fn choose_export_geff(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "tracks.geff",
            grana_i18n::dialog::export_geff(self.language),
        ) else {
            return;
        };
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_geff(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::GraphExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_trackmate(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "tracks.xml",
            grana_i18n::dialog::export_trackmate(self.language),
        ) else {
            return;
        };
        let inquiry = inquiry.filter(
            grana_i18n::dialog::filter_trackmate(self.language),
            &["xml"],
        );
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_trackmate(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::TrackExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_ctc(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            grana_interop::ctc::NAME,
            grana_i18n::dialog::export_ctc(self.language),
        ) else {
            return;
        };
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_ctc(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::TrackExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    pub(super) fn choose_export_localizations(&mut self, set: ObjectSetId) {
        let Some(inquiry) = self.track_inquiry(
            set,
            "localizations.hdf5",
            grana_i18n::dialog::export_picasso(self.language),
        ) else {
            return;
        };
        let inquiry = inquiry.filter(
            grana_i18n::dialog::filter_picasso(self.language),
            &["hdf5", "h5"],
        );
        self.ask(inquiry, move |session, path| {
            let Some(path) = path else {
                return;
            };
            if let Err(detail) = session.export_localizations(set, &path) {
                session
                    .notices
                    .say(Message::error(Notice::LocalizationExportFailed(
                        path.display().to_string(),
                        detail,
                    )));
            }
        });
    }

    fn track_inquiry(&self, set: ObjectSetId, suffix: &str, title: &str) -> Option<Inquiry> {
        let scene = self.document.scene.as_ref()?;
        let object = scene.objects.get(set)?;
        let suggested = format!(
            "{}-{}-{suffix}",
            crate::slug(scene.dataset.name()),
            object.key().as_str()
        );
        Some(Inquiry::save(title, suggested))
    }
}

struct FrameRow {
    time: u32,
    frame: Arc<ObjectFrame>,
    visible: Option<Vec<bool>>,
}

impl FrameRow {
    fn visible(&self, object: usize) -> bool {
        self.visible
            .as_ref()
            .is_none_or(|mask| mask.get(object).copied().unwrap_or(false))
    }
}

fn visible_frames(
    set: &grana_scene::ObjectSet,
    range: std::ops::Range<u32>,
) -> Result<Vec<FrameRow>, Fault> {
    let masked = set.filtered() || set.hidden_count() > 0;
    let mut rows = Vec::new();
    for time in range {
        let Some(frame) = set.frame_shared(time)? else {
            continue;
        };
        let visible = if masked {
            Some(
                (0..frame.object_count())
                    .map(|index| set.visible_object(time, index))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        } else {
            None
        };
        rows.push(FrameRow {
            time,
            frame,
            visible,
        });
    }
    Ok(rows)
}

struct GraphRequest {
    frames: Vec<FrameRow>,
    kind: ObjectKind,
    tracks: Option<Arc<TrackSet>>,
    floor: f32,
    axes: Axes,
    channels: usize,
    related: Vec<Related>,
    name: String,
    path: PathBuf,
}

struct TrackMateRequest {
    frames: Vec<FrameRow>,
    tracks: Option<Arc<TrackSet>>,
    floor: f32,
    axes: Axes,
    name: String,
    path: PathBuf,
}

struct TableRequest {
    frames: Vec<FrameRow>,
    metadata: grana_format::readout::localization::Metadata,
    path: PathBuf,
}

fn start_graph_export(request: GraphRequest) -> Writer {
    let label = Label::Graph(request.name.clone());
    let path = request.path.clone();
    Writer::start(label, path, move |cancel, progress, path| {
        let GraphRequest {
            frames,
            kind,
            tracks,
            floor,
            axes,
            channels,
            related,
            name,
            ..
        } = request;
        let total = 2 * frames.len() + 1;
        let lineage = lineage(&frames, tracks.as_deref(), floor, total, cancel, progress)?;
        if lineage.is_empty() {
            return Err(Fault::GeffObjectsEmpty { name });
        }
        let objects = objects(&frames, kind, channels, related, total, cancel, progress)?;
        progress(total, total);
        geff::write_objects(path, &lineage, &axes, &objects)
            .map_err(|error| Fault::external(error.to_string()))
    })
}

fn start_trackmate_export(request: TrackMateRequest) -> Writer {
    let TrackMateRequest {
        frames,
        tracks,
        floor,
        axes,
        name,
        path,
    } = request;
    let label = Label::Graph(name.clone());
    Writer::start(label, path, move |cancel, progress, path| {
        let total = frames.len() + 1;
        let lineage = lineage(&frames, tracks.as_deref(), floor, total, cancel, progress)?;
        if lineage.is_empty() {
            return Err(Fault::GeffObjectsEmpty { name });
        }
        progress(total, total);
        grana_interop::trackmate::write(path, &lineage, &axes)
            .map_err(|error| Fault::external(error.to_string()))
    })
}

fn start_table_export(request: TableRequest) -> Writer {
    let label = Label::Localizations;
    let path = request.path.clone();
    Writer::start(label, path, move |cancel, progress, path| {
        let TableRequest {
            frames, metadata, ..
        } = request;
        let total = frames.len() + 1;
        let mut table = grana_format::readout::localization::Table::new(path, metadata)
            .map_err(|error| Fault::external(error.to_string()))?;
        for (done, row) in frames.iter().enumerate() {
            if cancel.cancelled() {
                return Err(Fault::Cancelled);
            }
            for (index, spot) in row.frame.spots_of().iter().enumerate() {
                if !row.visible(index) {
                    continue;
                }
                table
                    .push(
                        row.time,
                        spot.center(),
                        spot.sigma(),
                        spot.quality(),
                        spot.group(),
                    )
                    .map_err(|error| Fault::external(error.to_string()))?;
            }
            progress(done + 1, total);
        }
        table
            .write()
            .map_err(|error| Fault::external(error.to_string()))?;
        progress(total, total);
        Ok(())
    })
}

fn lineage(
    frames: &[FrameRow],
    tracks: Option<&TrackSet>,
    floor: f32,
    total: usize,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Lineage, Fault> {
    let mut detections = Vec::new();
    let mut ids = HashMap::new();
    let mut next = 0u64;
    for (done, row) in frames.iter().enumerate() {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let spots = row.frame.spots_of();
        for (object, anchor) in row.frame.anchors().into_iter().enumerate() {
            if !row.visible(object) {
                continue;
            }
            let spot = spots.get(object).copied();
            let radius = spot.map_or_else(
                || {
                    let size = anchor.bounds().size();
                    (0.5 * size[0].max(size[1]).max(size[2])).max(floor)
                },
                |spot| spot.equivalent_radius().max(floor),
            );
            let quality = spot.map_or(DEFAULT_QUALITY, |spot| spot.quality());
            detections.push(Detection::new(
                next,
                row.time,
                anchor.position(),
                [radius; 3],
                quality,
            ));
            ids.insert(
                (
                    row.time,
                    row.frame
                        .id_of(object)
                        .expect("a spread object carries its id"),
                ),
                next,
            );
            next += 1;
        }
        progress(done + 1, total);
    }
    let mut edges = Vec::new();
    if let Some(tracks) = tracks {
        for track in tracks.tracks() {
            for pair in track.nodes().windows(2) {
                let source = ids.get(&(pair[0].time(), pair[0].id()));
                let target = ids.get(&(pair[1].time(), pair[1].id()));
                if let (Some(source), Some(target)) = (source, target) {
                    edges.push(Edge::new(*source, *target));
                }
            }
            for link in tracks.parents(track.id()) {
                let Some(parent) = tracks.track(link.parent()) else {
                    continue;
                };
                let ends = (
                    parent
                        .nodes()
                        .last()
                        .and_then(|node| ids.get(&(node.time(), node.id()))),
                    track
                        .nodes()
                        .first()
                        .and_then(|node| ids.get(&(node.time(), node.id()))),
                );
                if let (Some(source), Some(target)) = ends {
                    edges.push(match link.confidence() {
                        LinkConfidence::Solved(confidence) => {
                            Edge::solved(*source, *target, confidence)
                        }
                        LinkConfidence::Manual => Edge::new(*source, *target),
                    });
                }
            }
        }
    }
    Lineage::new(detections, edges).map_err(|error| Fault::external(error.to_string()))
}

fn objects(
    frames: &[FrameRow],
    kind: ObjectKind,
    channels: usize,
    related: Vec<Related>,
    total: usize,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Objects, Fault> {
    let kind = match kind {
        ObjectKind::Spots => geff::Kind::Points,
        ObjectKind::Surfaces | ObjectKind::Cells => geff::Kind::Surfaces,
        ObjectKind::Filaments | ObjectKind::Spines => geff::Kind::Filaments,
    };
    let mut shapes = Vec::new();
    let mut sources: Vec<Option<u32>> = Vec::new();
    let mut intensities = Vec::new();
    let mut measured = true;
    let offset = total - frames.len();
    for (done, row) in frames.iter().enumerate() {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let geometry = row
            .frame
            .geometry()
            .map_err(|error| Fault::external(error.to_string()))?;
        let table = row.frame.intensities();
        let complete = table.channels() == channels
            && table.objects() == row.frame.object_count()
            && (0..row.frame.object_count())
                .all(|object| (0..channels).all(|channel| table.object(object, channel).is_some()));
        measured &= complete;
        for object in 0..row.frame.object_count() {
            if !row.visible(object) {
                continue;
            }
            shapes.push(shape(&row.frame, geometry.as_deref(), object)?);
            sources.push(row.frame.source(object));
            if complete {
                intensities.push(
                    (0..channels)
                        .map(|channel| {
                            table
                                .object(object, channel)
                                .expect("the exported table measures every channel")
                        })
                        .collect::<Vec<_>>(),
                );
            }
        }
        progress(offset + done + 1, total);
    }
    let labels = if sources.iter().any(Option::is_some) {
        sources
            .into_iter()
            .map(|source| {
                source.map(u64::from).ok_or_else(|| {
                    Fault::external(
                        "the exported object set mixes source-labelled and unlabelled objects",
                    )
                })
            })
            .collect::<Result<Vec<_>, Fault>>()?
    } else {
        Vec::new()
    };
    Ok(Objects::new(
        kind,
        shapes,
        labels,
        measured.then_some(intensities),
        related,
    ))
}

fn shape(
    frame: &ObjectFrame,
    geometry: Option<&PackedMesh>,
    object: usize,
) -> Result<Shape, Fault> {
    match frame {
        ObjectFrame::Spots(_) => Ok(Shape::Point),
        ObjectFrame::Surfaces(set) => {
            let statistics = set
                .objects()
                .get(object)
                .ok_or(Fault::GeffSurfaceMissing { object })?;
            Ok(Shape::Surface {
                mesh: mesh(geometry, object)?,
                voxels: statistics.voxel_count(),
                volume: statistics.volume(),
                area: statistics.area(),
            })
        }
        ObjectFrame::Cells(set) => {
            let statistics = set
                .bodies()
                .objects()
                .get(object)
                .ok_or(Fault::GeffCellMissing { object })?;
            Ok(Shape::Surface {
                mesh: mesh(geometry, object)?,
                voxels: statistics.voxel_count(),
                volume: statistics.volume(),
                area: statistics.area(),
            })
        }
        ObjectFrame::Filaments(set) => {
            let statistics = set
                .objects()
                .get(object)
                .ok_or(Fault::GeffFilamentMissing { object })?;
            Ok(Shape::Filament {
                mesh: mesh(geometry, object)?,
                length: statistics.length(),
                diameter: statistics.diameter(),
                volume: statistics.volume(),
                branches: statistics.branches(),
                terminals: statistics.terminals(),
                junctions: statistics.junctions(),
                nodes: statistics.nodes(),
            })
        }
        ObjectFrame::Spines(set) => {
            let statistics = set
                .objects()
                .get(object)
                .ok_or(Fault::GeffFilamentMissing { object })?;
            Ok(Shape::Filament {
                mesh: mesh(geometry, object)?,
                length: statistics.length(),
                diameter: f64::from(statistics.head_diameter()),
                volume: 0.0,
                branches: 1,
                terminals: 1,
                junctions: 0,
                nodes: 2,
            })
        }
    }
}

fn mesh(geometry: Option<&PackedMesh>, object: usize) -> Result<Mesh, Fault> {
    let packed = geometry.ok_or(Fault::GeffMeshAbsent)?;
    let group = packed
        .groups()
        .get(object)
        .ok_or(Fault::GeffObjectMesh { object })?;
    let vertices = group.vertex_count() as usize;
    let mut positions = Vec::with_capacity(vertices);
    let mut normals = Vec::with_capacity(vertices);
    for vertex in 0..vertices {
        positions.push(packed.position(object, vertex));
        normals.push(packed.normal(object, vertex));
    }
    let mut indices = Vec::with_capacity(group.index_count() as usize);
    for triangle in 0..group.index_count() as usize / 3 {
        indices.extend_from_slice(&packed.triangle_vertices(object, triangle));
    }
    Ok(Mesh::new(positions, normals, indices))
}

fn related(
    scene: &Scene,
    set: &grana_scene::ObjectSet,
    path: &Path,
    image: Option<&Path>,
) -> Vec<Related> {
    let Some(base) = path.parent() else {
        return Vec::new();
    };
    let mut related = Vec::new();
    if let Some(export) = set.label_export()
        && let Some(path) = directory_relative(base, Path::new(export.path()))
    {
        related.push(Related::new("labels", &path, Some("seg_id")));
    }
    if scene.dataset.origin() == Origin::Zarr
        && let Some(image) = image
        && let Some(path) = directory_relative(base, image)
    {
        related.push(Related::new("image", &path, None));
    }
    related
}

fn directory_relative(base: &Path, target: &Path) -> Option<String> {
    let mut relative = relative(base, target)?;
    if !relative.ends_with('/') {
        relative.push('/');
    }
    Some(relative)
}

fn relative(base: &Path, target: &Path) -> Option<String> {
    let base = std::path::absolute(base).ok()?;
    let target = std::path::absolute(target).ok()?;
    let base = base.components().collect::<Vec<_>>();
    let target = target.components().collect::<Vec<_>>();
    let common = base
        .iter()
        .zip(&target)
        .take_while(|(left, right)| left == right)
        .count();
    if common == 0 {
        return None;
    }
    let mut parts = Vec::new();
    for _ in common..base.len() {
        parts.push("..".to_string());
    }
    for component in &target[common..] {
        parts.push(component.as_os_str().to_str()?.to_string());
    }
    if parts.is_empty() {
        return Some(".".to_string());
    }
    Some(parts.join("/"))
}
