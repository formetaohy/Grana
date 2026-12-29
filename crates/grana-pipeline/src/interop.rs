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

struct CtcSegment {
    id: u32,
    original: u32,
    track: grana_object::TrackId,
    begin: u32,
    end: u32,
    parent: u32,
}

pub fn export_ctc(
    scene: &Scene,
    set: ObjectSetId,
    folder: &Path,
    cancel: &Cancel,
) -> Result<(), Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
    let tracks = object.tracks().ok_or(Fault::ObjectTracksMissing)?;
    std::fs::create_dir_all(folder).map_err(|error| Fault::Create {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let source = object.source();
    let level = scene.dataset.pyramid().level(0);
    let extent = level.extent();
    let sizes = [extent.x(), extent.y(), extent.z()];
    let frame_count = scene.frame_count();
    let mut slot_tracks = Vec::with_capacity(frame_count as usize);
    for time in 0..frame_count {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let Some(frame) = source.frame(time)? else {
            slot_tracks.push(Vec::new());
            continue;
        };
        let mut held = vec![0u32; frame.object_count()];
        for (index, value) in held.iter_mut().enumerate() {
            if !source.visible_object(time, index)? {
                continue;
            }
            if let Some(id) = frame.id_of(index)
                && let Some(track) = tracks.set().track_at(time, id)
            {
                *value = track.raw();
            }
        }
        slot_tracks.push(held);
    }
    let render = |time: u32, assign: &[u32]| -> Result<Vec<u32>, Fault> {
        let Some(frame) = source.frame(time)? else {
            let voxels = (sizes[0] as usize)
                .checked_mul(sizes[1] as usize)
                .and_then(|plane| plane.checked_mul(sizes[2] as usize))
                .ok_or_else(|| Fault::external("the CTC frame dimensions overflow"))?;
            return Ok(vec![0u32; voxels]);
        };
        if let Some(map) = frame.label_map() {
            return Ok(map.render([0, 0, 0], sizes, assign));
        }
        let shape = frame
            .shape()
            .map_err(|error| Fault::external(error.to_string()))?;
        let raster = grana_object::LabelRaster::new(&shape, level);
        Ok(raster.render_visible_with(
            None,
            &|slot| assign[slot],
            0..sizes[0],
            0..sizes[1],
            0..sizes[2],
        ))
    };
    let mut present = Vec::with_capacity(frame_count as usize);
    for time in 0..frame_count {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let data = render(time, &slot_tracks[time as usize])?;
        let labels = data
            .into_iter()
            .filter(|value| *value != 0)
            .collect::<std::collections::BTreeSet<u32>>();
        present.push(labels);
    }
    let mut segments = Vec::<CtcSegment>::new();
    for track in tracks.set().tracks() {
        let raw = track.id().raw();
        let mut begin = None;
        for time in 0..=frame_count {
            let found = time < frame_count && present[time as usize].contains(&raw);
            match (begin, found) {
                (None, true) => begin = Some(time),
                (Some(start), false) => {
                    segments.push(CtcSegment {
                        id: 0,
                        original: raw,
                        track: track.id(),
                        begin: start,
                        end: time - 1,
                        parent: 0,
                    });
                    begin = None;
                }
                _ => {}
            }
        }
    }
    segments.sort_by_key(|segment| (segment.begin, segment.original));
    for (index, segment) in segments.iter_mut().enumerate() {
        segment.id = u32::try_from(index + 1).expect("CTC segment count fits u32");
    }
    if segments.len() > usize::from(u16::MAX) {
        return Err(Fault::external(format!(
            "the CTC export holds {} track segments where uint16 labels hold at most {}",
            segments.len(),
            u16::MAX
        )));
    }
    let mut daughters = vec![0usize; segments.len()];
    for child in 0..segments.len() {
        let mut links = tracks.set().parents(segments[child].track);
        let pair = match (links.next(), links.next()) {
            (Some(link), None) if link.kind() == grana_object::Link::Division => {
                Some(link.parent().raw())
            }
            _ => None,
        };
        let Some(parent_raw) = pair else {
            continue;
        };
        let Some(pindex) = segments.iter().position(|candidate| {
            candidate.original == parent_raw
                && candidate.end.checked_add(1) == Some(segments[child].begin)
        }) else {
            continue;
        };
        if daughters[pindex] >= 2 {
            continue;
        }
        segments[child].parent = segments[pindex].id;
        daughters[pindex] += 1;
    }
    let rows = segments
        .iter()
        .map(|segment| (segment.id, segment.begin, segment.end, segment.parent))
        .collect::<Vec<_>>();
    grana_interop::ctc::write(&folder.join(grana_interop::ctc::NAME), &rows)
        .map_err(|error| Fault::external(error.to_string()))?;
    let mut active = vec![std::collections::HashMap::<u32, u32>::new(); frame_count as usize];
    for segment in &segments {
        for time in segment.begin..=segment.end {
            active[time as usize].insert(segment.original, segment.id);
        }
    }
    for time in 0..frame_count {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        let assign = slot_tracks[time as usize]
            .iter()
            .map(|raw| active[time as usize].get(raw).copied().unwrap_or(0))
            .collect::<Vec<_>>();
        let data = render(time, &assign)?;
        let expected = present[time as usize]
            .iter()
            .map(|raw| active[time as usize][raw])
            .collect::<std::collections::BTreeSet<u32>>();
        let actual = data
            .iter()
            .copied()
            .filter(|value| *value != 0)
            .collect::<std::collections::BTreeSet<u32>>();
        if actual != expected {
            return Err(Fault::external(format!(
                "CTC frame {time} label support changed between passes"
            )));
        }
        let labels = data
            .into_iter()
            .map(|value| u16::try_from(value).expect("checked CTC label fits uint16"))
            .collect::<Vec<_>>();
        let path = folder.join(format!("mask{time:03}.tif"));
        grana_format::tiff::write_label_pages(&path, sizes[0], sizes[1], sizes[2], &labels)
            .map_err(|error| Fault::Write {
                path: path.display().to_string(),
                detail: error.to_string(),
            })?;
    }
    Ok(())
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
            sources.push(Some(
                u32::try_from(object + 1).expect("segment label fits u32"),
            ));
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
