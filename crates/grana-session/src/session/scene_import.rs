use glam::Vec3;
use grana_geometry::{Ball, Bounds, Mesh, MeshVertex, SurfaceShape, Union, ends};
use grana_object::{
    FilamentSet, FilamentStatistics, FilamentTopology, IntensityTable, ObjectIdSource, Occupancy,
    SampleStatistics, Skeleton, Spot, SpotSet, SurfaceMeasure, SurfaceSet, SurfaceStatistics,
    Truncation,
};
use grana_readout::{
    Imported, ImportedFilament, ImportedFrame, ImportedKind, ImportedObject, ImportedSample,
    ImportedSpot, ImportedSurface,
};
use grana_scene::{IntensitySource, ObjectKind};
use grana_store::SpillStore;

use super::intensity::{Sampled, Sampler};
use super::*;

#[derive(Default)]
struct Report {
    unmeasured: usize,
    lowest: Option<usize>,
    highest: Option<usize>,
    coverage: Option<f32>,
    outside: f32,
}

impl Report {
    fn record(&mut self, sampled: &Sampled) {
        self.lowest = Some(
            self.lowest
                .map_or(sampled.level, |held| held.min(sampled.level)),
        );
        self.highest = Some(
            self.highest
                .map_or(sampled.level, |held| held.max(sampled.level)),
        );
        self.coverage = Some(
            self.coverage
                .map_or(sampled.coverage, |held| held.min(sampled.coverage)),
        );
        self.outside = self.outside.max(sampled.outside);
    }

    fn levels(&self) -> Option<(usize, usize)> {
        Some((self.lowest?, self.highest?))
    }
}

struct Sampling<'a, 'b> {
    sampler: &'a mut Option<Sampler<'b>>,
    report: &'a mut Report,
    sampled: &'a mut usize,
}

impl Sampling<'_, '_> {
    fn surface(
        &mut self,
        time: u32,
        surface: &ImportedSurface,
    ) -> Result<Vec<Option<SampleStatistics>>, String> {
        let Some(sampler) = self.sampler.as_mut() else {
            return Err("the Imaris statistics do not measure every channel".to_string());
        };
        let measured = sampler.surface(time, surface)?;
        *self.sampled += 1;
        if !measured.measured {
            self.report.unmeasured += 1;
        }
        self.report.record(&measured);
        Ok(measured.intensities)
    }

    fn spot(
        &mut self,
        time: u32,
        spot: &ImportedSpot,
    ) -> Result<Vec<Option<SampleStatistics>>, String> {
        let Some(sampler) = self.sampler.as_mut() else {
            return Err("the Imaris statistics do not measure every channel".to_string());
        };
        let measured = sampler.spot(time, spot)?;
        *self.sampled += 1;
        if !measured.measured {
            self.report.unmeasured += 1;
        }
        self.report.record(&measured);
        Ok(measured.intensities)
    }

    fn filament(
        &mut self,
        time: u32,
        filament: &ImportedFilament,
    ) -> Result<Vec<Option<SampleStatistics>>, String> {
        let Some(sampler) = self.sampler.as_mut() else {
            return Err("the Imaris statistics do not measure every channel".to_string());
        };
        let measured = sampler.filament(time, filament)?;
        *self.sampled += 1;
        if !measured.measured {
            self.report.unmeasured += 1;
        }
        self.report.record(&measured);
        Ok(measured.intensities)
    }
}

impl Session {
    pub(super) fn import_scene(&mut self, imported: Imported, file: &str) {
        let channels = self.channels.clone();
        let Some(scene) = self.scene.as_mut() else {
            return;
        };
        assert!(
            scene.drifts().is_empty() && !scene.registration().aligned(),
            "geometry imported from another tool stands in the frame the volume starts in"
        );
        let count = scene.dataset.channels().len();
        let spacing = scene.dataset.spacing();
        let frames = scene.dataset.frame_count();
        let drifts = scene.drifts().clone();
        let store = Arc::clone(&self.store);
        let mut sampler = channels
            .as_deref()
            .map(|channels| Sampler::new(channels, drifts, imported_objects(&imported)));
        let geometry = Geometry {
            channels: count,
            spacing,
            frames,
        };
        let mut report = Report::default();
        let mut sampled = 0usize;
        let mut failed = Vec::new();
        {
            let mut sampling = Sampling {
                sampler: &mut sampler,
                report: &mut report,
                sampled: &mut sampled,
            };
            for object in imported.objects() {
                let intensities = if object
                    .frames()
                    .iter()
                    .all(|(_, frame)| frame.measured(count))
                {
                    IntensitySource::Statistics
                } else {
                    IntensitySource::Sampled
                };
                let set = scene.objects.attached(
                    kind_of(object.kind()),
                    object.name(),
                    file,
                    intensities,
                    &scene.dataset,
                );
                let Some(ids) = scene.objects.get(set).map(|held| held.id_source()) else {
                    continue;
                };
                let mut nodes = Vec::new();
                let mut frames_ids = Vec::new();
                let built = {
                    let objects = &mut scene.objects;
                    let mut install = |time: u32, frame: ObjectFrame| {
                        let centroids = frame.centroids();
                        let held = frame.ids().clone();
                        nodes.extend(centroids.into_iter().enumerate().filter_map(
                            |(index, centroid)| held.get(index).map(|id| (time, id, centroid)),
                        ));
                        frames_ids.push((time, held));
                        objects.install(set, time, frame);
                    };
                    match object.kind() {
                        ImportedKind::Surfaces => {
                            surfaces(object, &geometry, &store, &mut sampling, &mut install, &ids)
                        }
                        ImportedKind::Spots => {
                            spots(object, &geometry, &mut sampling, &mut install, &ids)
                        }
                        ImportedKind::Filaments => {
                            filaments(object, &geometry, &store, &mut sampling, &mut install, &ids)
                        }
                    }
                };
                match built {
                    Ok(installed) if installed > 0 => {}
                    Ok(_) => {
                        scene.objects.remove(set);
                        failed.push(ImportNote::new(
                            object.name(),
                            "the object holds no frame with geometry",
                        ));
                        continue;
                    }
                    Err(detail) => {
                        scene.objects.remove(set);
                        failed.push(ImportNote::new(object.name(), &detail));
                        continue;
                    }
                }
                if !object.links().is_empty() {
                    let at = |pair: &[u32; 2]| {
                        frames_ids
                            .iter()
                            .find(|(time, _)| *time == pair[0])
                            .and_then(|(_, ids)| ids.get(pair[1] as usize))
                            .map(|id| (pair[0], id))
                    };
                    let links = object
                        .links()
                        .iter()
                        .filter_map(|(source, target)| Some((at(source)?, at(target)?)))
                        .collect::<Vec<_>>();
                    match grana_object::TrackSet::linked(
                        scene.dataset.frame_interval(),
                        &nodes,
                        &links,
                    ) {
                        Ok(Some(tracks)) => {
                            scene.objects.install_tracks(set, tracks);
                        }
                        Ok(None) => {}
                        Err(detail) => failed.push(ImportNote::new(object.name(), &detail)),
                    }
                }
            }
        }
        let mut notes = Vec::new();
        if !failed.is_empty() {
            notes.push(format!(
                "the Imaris objects could not be read: {}",
                failed
                    .iter()
                    .map(|note| format!("{} ({})", note.name(), note.detail()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if sampled > 0 {
            let mut text = format!(
                "{sampled} Imaris objects held no statistics and were measured from the voxels inside them"
            );
            if let Some((lowest, highest)) = report.levels() {
                if lowest == highest {
                    text.push_str(&format!(" · at level {lowest}"));
                } else {
                    text.push_str(&format!(" · at levels {lowest}–{highest}"));
                }
            }
            if let Some(coverage) = report.coverage
                && coverage < 1.0
            {
                text.push_str(&format!(
                    " · each covered {:.0}% of its voxels",
                    f64::from(coverage) * 100.0
                ));
            }
            if report.unmeasured > 0 {
                text.push_str(&format!(
                    " · {} held no voxel inside and were sampled at their centre",
                    report.unmeasured
                ));
            }
            if report.outside > 0.0 {
                text.push_str(&format!(
                    " · up to {:.0}% of an object's bounds lay outside the dataset and stayed unsampled",
                    f64::from(report.outside) * 100.0
                ));
            }
            notes.push(text);
        }
        if !notes.is_empty() {
            self.message = Some(Message::info(notes.join(" · ")));
        }
        self.import = imported
            .diagnostics()
            .iter()
            .chain(failed.iter())
            .cloned()
            .collect();
        self.touch();
    }
}

type Install<'a> = &'a mut dyn FnMut(u32, ObjectFrame);

struct Geometry {
    channels: usize,
    spacing: Spacing,
    frames: u32,
}

fn imported_objects(imported: &Imported) -> u64 {
    imported
        .objects()
        .iter()
        .map(|object| {
            object
                .frames()
                .iter()
                .map(|(_, frame)| match frame {
                    ImportedFrame::Surfaces(items) => items.len() as u64,
                    ImportedFrame::Spots(items) => items.len() as u64,
                    ImportedFrame::Filaments(items) => items.len() as u64,
                })
                .sum::<u64>()
        })
        .sum()
}

fn kind_of(kind: ImportedKind) -> ObjectKind {
    match kind {
        ImportedKind::Surfaces => ObjectKind::Surfaces,
        ImportedKind::Spots => ObjectKind::Spots,
        ImportedKind::Filaments => ObjectKind::Filaments,
    }
}

fn surfaces(
    object: &ImportedObject,
    geometry: &Geometry,
    store: &Arc<SpillStore>,
    sampling: &mut Sampling<'_, '_>,
    install: Install<'_>,
    ids: &ObjectIdSource,
) -> Result<usize, String> {
    let (channels, spacing, frames) = (geometry.channels, geometry.spacing, geometry.frames);
    let mut installed = 0;
    for (time, frame) in object.frames() {
        if *time >= frames {
            continue;
        }
        let ImportedFrame::Surfaces(surfaces) = frame else {
            return Err("the object holds mixed frames".to_string());
        };
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut objects = Vec::new();
        let mut intensities = Vec::new();
        for (index, surface) in surfaces.iter().enumerate() {
            let statistics = statistics_of(surface, spacing)?;
            let samples = match surface.intensities() {
                Some(samples) if samples.len() == channels => samples
                    .iter()
                    .copied()
                    .map(|sample| Some(statistics_sample(sample)))
                    .collect::<Vec<_>>(),
                _ => sampling.surface(*time, surface)?,
            };
            let base = u32::try_from(vertices.len())
                .map_err(|_| "the surface holds more vertices than a mesh addresses".to_string())?;
            for (position, normal) in surface.vertices().iter().zip(surface.normals()) {
                vertices.push(MeshVertex::new(*position, *normal, index as u32));
            }
            for triangle in surface.triangles() {
                if triangle
                    .iter()
                    .any(|slot| *slot as usize >= surface.vertices().len())
                {
                    return Err(
                        "a surface triangle names a vertex the file does not hold".to_string()
                    );
                }
                indices.extend(triangle.map(|slot| base + slot));
            }
            objects.push(statistics);
            intensities.extend(samples);
        }
        if vertices.is_empty() || indices.is_empty() {
            continue;
        }
        let mesh = Mesh::new(vertices, indices);
        let table = IntensityTable::new(channels, intensities);
        let ids = ids.commit(objects.len());
        let set = SurfaceSet::paged(0, ids, store, mesh, objects, table)
            .map_err(|error| error.to_string())?;
        install(*time, ObjectFrame::Surfaces(set));
        installed += 1;
    }
    Ok(installed)
}

fn spots(
    object: &ImportedObject,
    geometry: &Geometry,
    sampling: &mut Sampling<'_, '_>,
    install: Install<'_>,
    ids: &ObjectIdSource,
) -> Result<usize, String> {
    let (channels, frames) = (geometry.channels, geometry.frames);
    let mut installed = 0;
    for (time, frame) in object.frames() {
        if *time >= frames {
            continue;
        }
        let ImportedFrame::Spots(spots) = frame else {
            return Err("the object holds mixed frames".to_string());
        };
        let mut held = Vec::with_capacity(spots.len());
        let mut intensities = Vec::new();
        for spot in spots {
            let samples = match spot.intensities() {
                Some(samples) if samples.len() == channels => samples
                    .iter()
                    .copied()
                    .map(|sample| Some(statistics_sample(sample)))
                    .collect::<Vec<_>>(),
                _ => sampling.spot(*time, spot)?,
            };
            held.push(Spot::new(spot.center(), spot.radius(), 0.0));
            intensities.extend(samples);
        }
        if held.is_empty() {
            continue;
        }
        let table = IntensityTable::new(channels, intensities);
        install(
            *time,
            ObjectFrame::Spots(Arc::new(SpotSet::new(
                0,
                ids.commit(held.len()),
                held,
                table,
            ))),
        );
        installed += 1;
    }
    Ok(installed)
}

fn filaments(
    object: &ImportedObject,
    geometry: &Geometry,
    store: &Arc<SpillStore>,
    sampling: &mut Sampling<'_, '_>,
    install: Install<'_>,
    ids: &ObjectIdSource,
) -> Result<usize, String> {
    let (channels, frames) = (geometry.channels, geometry.frames);
    let mut installed = 0;
    for (time, frame) in object.frames() {
        if *time >= frames {
            continue;
        }
        let ImportedFrame::Filaments(filaments) = frame else {
            return Err("the object holds mixed frames".to_string());
        };
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut objects = Vec::new();
        let mut skeletons = Vec::new();
        let mut intensities = Vec::new();
        for filament in filaments {
            let edges = filament
                .edges()
                .iter()
                .copied()
                .filter(|edge| joins(filament.positions(), *edge))
                .collect::<Vec<_>>();
            if edges.is_empty() {
                continue;
            }
            let index = objects.len() as u32;
            let balls = balls(filament, &edges);
            let Some(union) = Union::new(balls.clone()) else {
                continue;
            };
            let (mut shaped, faces) = union.mesh(index);
            let base = vertices.len() as u32;
            vertices.append(&mut shaped);
            indices.extend(faces.into_iter().map(|vertex| vertex + base));
            let skeleton = centreline(filament, &edges);
            objects.push(measures(filament, &edges, &union, &skeleton)?);
            skeletons.push(skeleton);
            let samples = match filament.intensities() {
                Some(samples) if samples.len() == channels => samples
                    .iter()
                    .copied()
                    .map(|sample| Some(statistics_sample(sample)))
                    .collect(),
                _ => sampling.filament(*time, filament)?,
            };
            intensities.extend(samples);
        }
        if vertices.is_empty() || indices.is_empty() {
            continue;
        }
        let mesh = Mesh::new(vertices, indices);
        let table = IntensityTable::new(channels, intensities);
        let ids = ids.commit(objects.len());
        let set = FilamentSet::paged(0, ids, store, mesh, objects, skeletons, table)
            .map_err(|error| error.to_string())?;
        install(*time, ObjectFrame::Filaments(set));
        installed += 1;
    }
    Ok(installed)
}

fn joins(positions: &[[f32; 3]], edge: [u32; 2]) -> bool {
    let (Some(first), Some(second)) = (
        positions.get(edge[0] as usize),
        positions.get(edge[1] as usize),
    ) else {
        return false;
    };
    edge[0] != edge[1] && first != second
}

fn balls(filament: &ImportedFilament, edges: &[[u32; 2]]) -> Vec<Ball> {
    let positions = filament.positions();
    let radii = filament.radii();
    let mut balls = Vec::new();
    for edge in edges {
        let first = positions[edge[0] as usize];
        let second = positions[edge[1] as usize];
        let reach = Vec3::from(first).distance(Vec3::from(second));
        if !(reach.is_finite() && reach > 0.0) {
            continue;
        }
        let step = radii[edge[0] as usize].min(radii[edge[1] as usize]);
        let count = (reach / step).ceil().max(1.0);
        for index in 0..count as usize {
            let fraction = index as f32 / count;
            let center =
                [0, 1, 2].map(|axis| first[axis] + (second[axis] - first[axis]) * fraction);
            let radius = radii[edge[0] as usize]
                + (radii[edge[1] as usize] - radii[edge[0] as usize]) * fraction;
            balls.push(Ball::new(center, radius));
        }
    }
    if let Some(last) = edges.last() {
        balls.push(Ball::new(
            positions[last[1] as usize],
            radii[last[1] as usize],
        ));
    }
    balls
}

fn centreline(filament: &ImportedFilament, edges: &[[u32; 2]]) -> Skeleton {
    let positions = filament.positions();
    let radii = filament.radii();
    let nodes = positions
        .iter()
        .zip(radii)
        .map(|(position, radius)| [position[0], position[1], position[2], *radius])
        .collect::<Vec<_>>();
    Skeleton::new(nodes, edges.to_vec())
}

fn measures(
    filament: &ImportedFilament,
    edges: &[[u32; 2]],
    union: &Union,
    skeleton: &Skeleton,
) -> Result<FilamentStatistics, String> {
    let positions = filament.positions();
    let mut moment = Vec3::ZERO;
    for edge in edges {
        let (first, second) = (
            Vec3::from(positions[edge[0] as usize]),
            Vec3::from(positions[edge[1] as usize]),
        );
        let distance = f64::from(first.distance(second));
        if !(distance.is_finite() && distance > 0.0) {
            continue;
        }
        moment += (first + second) * (0.5 * distance as f32);
    }
    let measures = skeleton.measures();
    let (length, diameter) = (measures.length(), measures.diameter());
    let mut degree = vec![0u32; positions.len()];
    for edge in edges {
        degree[edge[0] as usize] += 1;
        degree[edge[1] as usize] += 1;
    }
    let branches = degree.iter().filter(|degree| **degree != 2).count();
    let volume = union.volume();
    if !(length.is_finite() && length > 0.0 && volume.is_finite() && volume > 0.0) {
        return Err("a filament holds no measurable length".to_string());
    }
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    for position in positions {
        for (axis, value) in position.iter().enumerate() {
            low[axis] = low[axis].min(*value);
            high[axis] = high[axis].max(*value);
        }
    }
    let ends = ends(edges, positions.len());
    let nodes = positions.len().min(u32::MAX as usize) as u32;
    let centroid = moment / length as f32;
    Ok(FilamentStatistics::new(
        length,
        diameter,
        volume,
        FilamentTopology::new(
            branches.max(1) as u32,
            ends.terminals,
            ends.junctions,
            nodes,
        ),
        centroid.to_array(),
        Bounds::new(low, high),
    ))
}

fn statistics_sample(sample: ImportedSample) -> SampleStatistics {
    SampleStatistics::new(
        sample.mean(),
        sample.minimum(),
        sample.maximum(),
        sample.deviation(),
        sample.sum(),
    )
}

fn statistics_of(surface: &ImportedSurface, spacing: Spacing) -> Result<SurfaceStatistics, String> {
    let vertices = surface.vertices();
    let triangles = surface.triangles();
    if vertices.is_empty() || triangles.is_empty() {
        return Err("the surface is empty".to_string());
    }
    let point = |index: usize| Vec3::from(vertices[index]);
    let mut area = 0.0f64;
    let mut signed = 0.0f64;
    let mut moment = Vec3::ZERO;
    for triangle in triangles {
        let [first, second, third] = [
            point(triangle[0] as usize),
            point(triangle[1] as usize),
            point(triangle[2] as usize),
        ];
        let cross = (second - first).cross(third - first);
        area += 0.5 * f64::from(cross.length());
        let volume = f64::from(first.dot(second.cross(third)));
        signed += volume;
        moment += (first + second + third) * (0.25 * volume as f32);
    }
    let volume = signed.abs() / 6.0;
    if !volume.is_finite()
        || volume <= 1.0e-9
        || !area.is_finite()
        || area <= 1.0e-9
        || signed.abs() < 1.0e-9
    {
        return Err("the surface encloses no volume".to_string());
    }
    let centroid = moment / signed as f32;
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    for vertex in vertices {
        for (axis, value) in vertex.iter().enumerate() {
            low[axis] = low[axis].min(*value);
            high[axis] = high[axis].max(*value);
        }
    }
    if !centroid.is_finite() || !low.iter().chain(high.iter()).all(|value| value.is_finite()) {
        return Err("the surface names a degenerate extent".to_string());
    }
    let voxels = (volume / f64::from(spacing.volume().max(1.0e-9)))
        .round()
        .max(1.0) as u64;
    Ok(SurfaceStatistics::new(
        Occupancy::new(voxels, volume),
        SurfaceMeasure::new(area, volume),
        centroid.to_array(),
        Bounds::new(low, high),
        SurfaceShape::of(vertices, triangles),
        Truncation::Complete,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_a_tetrahedron() {
        let vertices = vec![
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.0, 0.0, 2.0],
        ];
        let normals = vec![[0.0, 1.0, 0.0]; 4];
        let triangles = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let surface = ImportedSurface::new(vertices, normals, triangles, Vec::new());
        let statistics = statistics_of(&surface, Spacing::new(0.5, 0.5, 2.0))
            .expect("the tetrahedron has a volume");
        assert!((statistics.volume() - 4.0 / 3.0).abs() <= 1.0e-4);
        assert!(statistics.area() > 6.0);
        assert_eq!(statistics.centroid(), [0.5, 0.5, 0.5]);
        assert_eq!(statistics.voxel_count(), 3);
    }
}
