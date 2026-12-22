use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_geometry::PackedMesh;
use grana_interop::geff;
use grana_interop::tracks::Axes;
use grana_interop::{Detection, Edge, Lineage, Mesh, Objects, Related, Shape};
use grana_object::{LinkConfidence, TrackSet};
use grana_scene::{ObjectFrame, ObjectKind, ObjectSetId, Origin, Scene};

const DEFAULT_QUALITY: f32 = 0.0;

pub struct GeffRequest {
    frames: Vec<FrameRow>,
    kind: ObjectKind,
    tracks: Option<Arc<TrackSet>>,
    floor: f32,
    axes: Axes,
    channels: usize,
    related: Vec<Related>,
    name: String,
    path: std::path::PathBuf,
}

impl GeffRequest {
    pub fn new(
        scene: &Scene,
        set: ObjectSetId,
        path: &Path,
        image: Option<&Path>,
    ) -> Result<Self, Fault> {
        let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
        let frames = visible_frames(object, 0..scene.frame_count())?;
        let tracks = object.tracks().map(|layer| layer.shared_set());
        let spacing = scene.dataset.spacing();
        let axes = Axes::new(
            [spacing.x(), spacing.y(), spacing.z()],
            scene.dataset.frame_interval(),
        );
        let voxel = scene.dataset.voxel_size().min_element();
        Ok(Self {
            frames,
            kind: object.kind(),
            tracks,
            floor: (0.5 * voxel).max(1.0e-6),
            axes,
            channels: scene.dataset.channels().len(),
            related: related(scene, object, path, image),
            name: object.name().to_string(),
            path: path.to_path_buf(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(
        self,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
        path: &Path,
    ) -> Result<(), Fault> {
        let Self {
            frames,
            kind,
            tracks,
            floor,
            axes,
            channels,
            related,
            name,
            ..
        } = self;
        let total = 2 * frames.len() + 1;
        let lineage = lineage(&frames, tracks.as_deref(), floor, total, cancel, progress)?;
        if lineage.is_empty() {
            return Err(Fault::GeffObjectsEmpty { name });
        }
        let objects = objects(&frames, kind, channels, related, total, cancel, progress)?;
        progress(total, total);
        geff::write_objects(path, &lineage, &axes, &objects)
            .map_err(|error| Fault::external(error.to_string()))
    }
}

pub struct TrackMateRequest {
    frames: Vec<FrameRow>,
    tracks: Option<Arc<TrackSet>>,
    floor: f32,
    axes: Axes,
    name: String,
    path: std::path::PathBuf,
}

impl TrackMateRequest {
    pub fn new(scene: &Scene, set: ObjectSetId, path: &Path) -> Result<Self, Fault> {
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
        Ok(Self {
            frames,
            tracks,
            floor: (0.5 * voxel).max(1.0e-6),
            axes,
            name: object.name().to_string(),
            path: path.to_path_buf(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(
        self,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
        path: &Path,
    ) -> Result<(), Fault> {
        let Self {
            frames,
            tracks,
            floor,
            axes,
            name,
            ..
        } = self;
        let total = frames.len() + 1;
        let lineage = lineage(&frames, tracks.as_deref(), floor, total, cancel, progress)?;
        if lineage.is_empty() {
            return Err(Fault::GeffObjectsEmpty { name });
        }
        progress(total, total);
        grana_interop::trackmate::write(path, &lineage, &axes)
            .map_err(|error| Fault::external(error.to_string()))
    }
}

pub fn export_ctc(scene: &Scene, set: ObjectSetId, folder: &Path) -> Result<(), Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let tracks = object.tracks().ok_or(Fault::ObjectTracksMissing)?;
    std::fs::create_dir_all(folder).map_err(|error| Fault::Create {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_interop::ctc::write(&folder.join(grana_interop::ctc::NAME), tracks.set())
        .map_err(|error| Fault::external(error.to_string()))?;
    let source = object.source();
    let pyramid = scene.dataset.pyramid();
    let level = pyramid.level(0);
    let extent = level.extent();
    let sizes = [extent.x(), extent.y(), extent.z()];
    let ranges = [0..sizes[0], 0..sizes[1], 0..sizes[2]];
    for time in 0..scene.frame_count() {
        let frame = source.frame(time)?.ok_or_else(|| {
            Fault::external(format!(
                "the tracking set holds no frame {time} for the CTC export"
            ))
        })?;
        let shape = frame
            .shape()
            .map_err(|error| Fault::external(error.to_string()))?;
        let raster = grana_object::LabelRaster::new(&shape, level);
        let visible = (0..frame.object_count())
            .map(|index| source.visible_object(time, index))
            .collect::<Result<Vec<_>, _>>()?;
        let labels = (0..frame.object_count())
            .map(|index| {
                frame
                    .id_of(index)
                    .and_then(|id| tracks.set().track_at(time, id))
                    .map_or(0, |track| track.raw())
            })
            .collect::<Vec<_>>();
        let data = raster.render_visible_with(
            Some(&visible),
            &|object| labels.get(object).copied().unwrap_or(0),
            ranges[0].clone(),
            ranges[1].clone(),
            ranges[2].clone(),
        );
        let path = folder.join(format!("mask{time:03}.tif"));
        write_mask_tiff(scene, level, &path, &data)?;
    }
    Ok(())
}

fn write_mask_tiff(
    scene: &Scene,
    level: grana_core::Level,
    path: &Path,
    labels: &[u32],
) -> Result<(), Fault> {
    let maximum = labels.iter().copied().max().unwrap_or(0);
    if maximum > u32::from(u16::MAX) {
        return Err(Fault::external(format!(
            "the CTC mask cannot store the track label {maximum} in uint16"
        )));
    }
    let data = labels.iter().map(|value| *value as u16).collect::<Vec<_>>();
    let extent = level.extent();
    let fill = move |block: grana_format::archive::Block| -> Result<grana_core::VoxelData, String> {
        let mut values = Vec::with_capacity(block.voxels());
        for z in 0..block.extent[2] {
            for y in 0..block.extent[1] {
                for x in 0..block.extent[0] {
                    let at = [
                        block.origin[0] + x,
                        block.origin[1] + y,
                        block.origin[2] + z,
                    ];
                    let index = at[0] as usize
                        + extent.x() as usize
                            * (at[1] as usize + extent.y() as usize * at[2] as usize);
                    values.push(data[index]);
                }
            }
        }
        Ok(grana_core::VoxelData::U16(values))
    };
    let channel = grana_format::archive::Channel {
        name: "labels",
        tint: [1.0, 1.0, 1.0],
        data: grana_core::Intensity::new(0.0, f32::from(u16::MAX)),
        window: grana_core::Intensity::new(1.0, f32::from(u16::MAX)),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: grana_core::NoData::U16(0),
        semantics: grana_core::VoxelSemantics::Scalar,
    };
    let cancel = grana_base::sync::Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    let mut spec = grana_format::archive::ImageSpec {
        name: "mask",
        channels: std::slice::from_ref(&channel),
        levels: std::slice::from_ref(&level),
        placement: scene.dataset.pyramid().placement(),
        frames: 1,
        interval: Some(1.0),
        sample: grana_core::VoxelFormat::U16,
        calibration: scene.dataset.pyramid().calibration(),
        orientations: [None; 3],
        fill: grana_format::archive::Fill::EveryLevel(&fill),
        cancel: &cancel,
        progress: &mut progress,
        sidecar: None,
        metadata: &[],
    };
    grana_format::tiff::write_archive(path, &mut spec)
        .map_err(|error| Fault::Write {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
        .map(|_| ())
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
