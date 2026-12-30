use grana_base::sync::Cancel;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use grana_core::{Level, VoxelData};
use grana_geometry::{Bounds, Mesh, MeshVertex, SurfaceShape};
use grana_interop::{Kind, Objects, Shape};
use grana_object::{
    FilamentSet, FilamentStatistics, FilamentTopology, IntensityTable, ObjectIds, RADIUS_PER_SIGMA,
    SampleStatistics, Skeleton, Spot, SpotSet, SurfaceSet, SurfaceStatistics,
};
use grana_scene::{Drifts, ObjectFrame};
use grana_store::SpillStore;

use crate::channels::Channels;
use crate::event::Event;
use grana_base::fault::Fault;

pub struct InteropRequest {
    file: String,
    drifts: Drifts,
    store: Arc<SpillStore>,
}

impl InteropRequest {
    pub fn new(file: &str, drifts: Drifts, store: Arc<SpillStore>) -> Self {
        assert!(!file.trim().is_empty(), "an import names a track file");
        Self {
            file: file.to_string(),
            drifts,
            store,
        }
    }

    pub fn file(&self) -> &str {
        &self.file
    }
}

pub fn interop(
    reader: &Channels,
    request: InteropRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let level = reader.pyramid().level(0);
    let fallback = level.spacing().axes();
    let extent = level.extent();
    let extent = [extent.x(), extent.y(), extent.z()];
    let (lineage, objects) =
        grana_interop::tracks::read_objects(Path::new(&request.file), fallback, Some(extent))
            .map_err(|error| Fault::Read {
                path: request.file.clone(),
                detail: error.to_string(),
            })?;
    let tracks = lineage
        .tracks(reader.pyramid().frame_interval())
        .map_err(|error| Fault::Read {
            path: request.file.clone(),
            detail: error.to_string(),
        })?;
    let frames = group(&lineage);
    let total = frames.len();
    sink(Event::Progress {
        time: 0,
        done: 0,
        total,
    });
    let samples = samples(&lineage, &objects, reader.pyramid().channel_count());
    for (index, (time, slots)) in frames.iter().enumerate() {
        if cancel.cancelled() {
            return Ok(());
        }
        let detections = lineage.detections();
        let ids = ObjectIds::new(
            slots
                .iter()
                .map(|slot| lineage.object_id(*slot))
                .collect::<Vec<_>>(),
        );
        let frame = match objects.kind() {
            Kind::Points => {
                let spots = slots
                    .iter()
                    .map(|slot| spot(&detections[*slot]))
                    .collect::<Vec<_>>();
                let table = intensities(
                    reader, &request, *time, slots, detections, &objects, &samples, cancel,
                )?;
                ObjectFrame::Spots(Arc::new(
                    SpotSet::new(0, ids, spots, table).with_sources(sources(slots, &objects)?),
                ))
            }
            Kind::Surfaces => {
                let (mesh, statistics) = surfaces(slots, detections, &objects)?;
                let table = intensities(
                    reader, &request, *time, slots, detections, &objects, &samples, cancel,
                )?;
                ObjectFrame::Surfaces(
                    SurfaceSet::paged(0, ids, &request.store, mesh, statistics, table)
                        .map_err(|error| Fault::external(error.to_string()))?
                        .with_sources(sources(slots, &objects)?),
                )
            }
            Kind::Filaments => {
                let (mesh, statistics) = filaments(slots, detections, &objects)?;
                let table = intensities(
                    reader, &request, *time, slots, detections, &objects, &samples, cancel,
                )?;
                let skeletons = vec![Skeleton::default(); statistics.len()];
                ObjectFrame::Filaments(
                    FilamentSet::paged(0, ids, &request.store, mesh, statistics, skeletons, table)
                        .map_err(|error| Fault::external(error.to_string()))?
                        .with_sources(sources(slots, &objects)?),
                )
            }
        };
        sink(Event::Frame { time: *time, frame });
        sink(Event::Progress {
            time: *time,
            done: index + 1,
            total,
        });
    }
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Tracks(tracks));
    sink(Event::Done);
    Ok(())
}

fn sources(slots: &[usize], objects: &Objects) -> Result<Vec<u32>, Fault> {
    if objects.labels().is_empty() {
        return Ok(Vec::new());
    }
    slots
        .iter()
        .map(|slot| {
            let label = objects.labels()[*slot];
            u32::try_from(label).map_err(|_| {
                Fault::external(format!(
                    "the segmentation label {label} exceeds the source label range"
                ))
            })
        })
        .collect()
}

fn spot(detection: &grana_interop::Detection) -> Spot {
    Spot::gaussian(
        detection.position(),
        detection.radii().map(|radius| radius / RADIUS_PER_SIGMA),
        detection.quality(),
    )
}

fn group(lineage: &grana_interop::Lineage) -> Vec<(u32, Vec<usize>)> {
    let mut frames: Vec<(u32, Vec<usize>)> = Vec::new();
    for (slot, detection) in lineage.detections().iter().enumerate() {
        match frames.last_mut() {
            Some((time, slots)) if *time == detection.time() => slots.push(slot),
            _ => frames.push((detection.time(), vec![slot])),
        }
    }
    frames
}

fn samples(
    lineage: &grana_interop::Lineage,
    objects: &Objects,
    channels: usize,
) -> Option<HashMap<u64, Vec<SampleStatistics>>> {
    let values = objects.intensities()?;
    if values.len() != lineage.len() || objects.channels() == 0 || objects.channels() != channels {
        return None;
    }
    Some(
        lineage
            .detections()
            .iter()
            .zip(values)
            .map(|(detection, samples)| (detection.id(), samples.clone()))
            .collect(),
    )
}

fn surfaces(
    slots: &[usize],
    detections: &[grana_interop::Detection],
    objects: &Objects,
) -> Result<(Mesh, Vec<SurfaceStatistics>), Fault> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut statistics = Vec::with_capacity(slots.len());
    for (object, slot) in slots.iter().enumerate() {
        let shape = &objects.shapes()[*slot];
        let Shape::Surface {
            mesh,
            voxels,
            volume,
            area,
        } = shape
        else {
            return Err(Fault::GraphNotSurface);
        };
        let base = vertices.len() as u32;
        for (position, normal) in mesh.positions().iter().zip(mesh.normals()) {
            vertices.push(MeshVertex::new(*position, *normal, object as u32));
        }
        for index in mesh.indices() {
            indices.push(base + index);
        }
        let bounds = bounds(mesh.positions());
        statistics.push(SurfaceStatistics::new(
            grana_object::Occupancy::new(*voxels, *volume),
            grana_object::SurfaceMeasure::new(
                *area,
                grana_geometry::enclosed_volume(
                    mesh.positions(),
                    mesh.indices().as_chunks::<3>().0,
                ),
            ),
            detections[*slot].position(),
            bounds,
            SurfaceShape::of(mesh.positions(), mesh.indices().as_chunks::<3>().0),
            grana_object::Truncation::Complete,
        ));
    }
    Ok((Mesh::new(vertices, indices), statistics))
}

fn filaments(
    slots: &[usize],
    detections: &[grana_interop::Detection],
    objects: &Objects,
) -> Result<(Mesh, Vec<FilamentStatistics>), Fault> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut statistics = Vec::with_capacity(slots.len());
    for (object, slot) in slots.iter().enumerate() {
        let shape = &objects.shapes()[*slot];
        let Shape::Filament {
            mesh,
            length,
            diameter,
            volume,
            branches,
            terminals,
            junctions,
            nodes,
        } = shape
        else {
            return Err(Fault::GraphNotFilament);
        };
        let base = vertices.len() as u32;
        for (position, normal) in mesh.positions().iter().zip(mesh.normals()) {
            vertices.push(MeshVertex::new(*position, *normal, object as u32));
        }
        for index in mesh.indices() {
            indices.push(base + index);
        }
        statistics.push(FilamentStatistics::new(
            *length,
            *diameter,
            *volume,
            FilamentTopology::new(*branches, *terminals, *junctions, *nodes),
            detections[*slot].position(),
            bounds(mesh.positions()),
        ));
    }
    Ok((Mesh::new(vertices, indices), statistics))
}

fn bounds(positions: &[[f32; 3]]) -> Bounds {
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    for position in positions {
        for (axis, value) in position.iter().enumerate() {
            low[axis] = low[axis].min(*value);
            high[axis] = high[axis].max(*value);
        }
    }
    Bounds::new(low, high)
}

#[allow(clippy::too_many_arguments)]
fn intensities(
    reader: &Channels,
    request: &InteropRequest,
    time: u32,
    slots: &[usize],
    detections: &[grana_interop::Detection],
    objects: &Objects,
    samples: &Option<HashMap<u64, Vec<SampleStatistics>>>,
    cancel: &Cancel,
) -> Result<IntensityTable, Fault> {
    if let Some(samples) = samples {
        let channels = objects.channels();
        let mut values = Vec::with_capacity(slots.len() * channels);
        for slot in slots {
            let detection = &detections[*slot];
            let measured = samples
                .get(&detection.id())
                .ok_or_else(|| Fault::GraphNoIntensity {
                    node: detection.id().to_string(),
                })?;
            values.extend(measured.iter().copied().map(Some));
        }
        return Ok(IntensityTable::new(channels, values));
    }
    let spots = slots
        .iter()
        .map(|slot| spot(&detections[*slot]))
        .collect::<Vec<_>>();
    measure(
        reader,
        reader.pyramid().level(0),
        time,
        &spots,
        &request.drifts.warps(time, reader.pyramid().channel_count()),
        cancel,
    )
}

fn measure(
    reader: &Channels,
    info: Level,
    time: u32,
    spots: &[Spot],
    warps: &grana_warp::Warps,
    cancel: &Cancel,
) -> Result<IntensityTable, Fault> {
    let channels = reader.pyramid().channel_count();
    let extent = info.extent();
    let dims = [extent.x(), extent.y(), extent.z()];
    let span = info.spacing();
    let step = [span.x(), span.y(), span.z()];
    let mut values = vec![None; spots.len() * channels];
    for channel in 0..channels {
        for (slot, spot) in spots.iter().enumerate() {
            let center = spot.center();
            let ellipsoid = spot.ellipsoid();
            let radii = ellipsoid.radii();
            let mut voxel = [0.0f32; 3];
            let mut low = [0u32; 3];
            let mut high = [0u32; 3];
            for axis in 0..3 {
                voxel[axis] = info.voxel_of(center)[axis] - 0.5;
                let reach = radii[axis] / step[axis];
                low[axis] = (voxel[axis] - reach)
                    .floor()
                    .clamp(0.0, (dims[axis] - 1) as f32) as u32;
                high[axis] = (voxel[axis] + reach)
                    .ceil()
                    .clamp(0.0, (dims[axis] - 1) as f32) as u32;
            }
            let ranges = [
                low[0]..high[0] + 1,
                low[1]..high[1] + 1,
                low[2]..high[2] + 1,
            ];
            let data: VoxelData = reader
                .read_region(time, 0, channel, &ranges, warps, cancel)
                .map_err(|error| Fault::external(error.to_string()))?;
            let mut samples = vec![0.0f64; data.voxel_count()];
            data.write_wide_values_absent_as_nan(
                reader.pyramid().channels()[channel].no_data(),
                &mut samples,
            );
            let size = [
                (ranges[0].end - ranges[0].start) as usize,
                (ranges[1].end - ranges[1].start) as usize,
                (ranges[2].end - ranges[2].start) as usize,
            ];
            let mut accumulator = grana_object::SampleAccumulator::new();
            let mut sampled = false;
            for z in 0..size[2] {
                for y in 0..size[1] {
                    for x in 0..size[0] {
                        let position = info.voxel_center([
                            (low[0] + x as u32) as f32,
                            (low[1] + y as u32) as f32,
                            (low[2] + z as u32) as f32,
                        ]);
                        if ellipsoid.contains(position) {
                            accumulator.push(samples[x + size[0] * (y + size[1] * z)]);
                            sampled = true;
                        }
                    }
                }
            }
            if !sampled {
                let nearest = [
                    (voxel[0].round() as u32).clamp(low[0], high[0]) - low[0],
                    (voxel[1].round() as u32).clamp(low[1], high[1]) - low[1],
                    (voxel[2].round() as u32).clamp(low[2], high[2]) - low[2],
                ];
                let index = nearest[0] as usize
                    + size[0] * (nearest[1] as usize + size[1] * nearest[2] as usize);
                accumulator.push(samples[index]);
            }
            values[slot * channels + channel] = accumulator.statistics();
        }
    }
    Ok(IntensityTable::new(channels, values))
}
