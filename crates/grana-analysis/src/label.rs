use std::collections::{HashMap, HashSet};

use grana_geometry::{Bounds, Mesh, SurfaceShape};
use grana_object::{
    IntensityTable, ObjectIds, SampleAccumulator, SurfaceSet, SurfaceStatistics, Truncation,
};
use grana_volume::{Level, NoData, VoxelData};

use crate::cube::CubeSet;
use crate::trace::{TraceBand, Tracer};

pub(crate) const NEIGHBOURS: [[i64; 3]; 6] = [
    [-1, 0, 0],
    [1, 0, 0],
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
];

struct Object {
    label: u32,
    voxels: u64,
    sum: [f64; 3],
    low: [u32; 3],
    high: [u32; 3],
    accumulators: Vec<SampleAccumulator>,
}

pub struct LabelSlab<'a> {
    pub origin: [u32; 3],
    pub shift: [u32; 3],
    pub core: [u32; 3],
    pub extent: [u32; 3],
    pub labels: &'a [u32],
    pub channels: &'a [VoxelData],
    pub truncated: &'a [u32],
}

pub struct LabelBuilder {
    level: usize,
    info: Level,
    channels: usize,
    no_data: Vec<Option<NoData>>,
    objects: Vec<Object>,
    index: HashMap<u32, usize>,
    truncated: HashSet<u32>,
    tracer: Tracer,
    sealing: bool,
}

impl LabelBuilder {
    pub fn new(level: usize, info: Level, no_data: &[Option<NoData>]) -> Self {
        assert!(
            !no_data.is_empty(),
            "a label image measures at least one channel"
        );
        Self {
            level,
            info,
            channels: no_data.len(),
            no_data: no_data.to_vec(),
            objects: Vec::new(),
            index: HashMap::new(),
            truncated: HashSet::new(),
            tracer: Tracer::new(),
            sealing: false,
        }
    }

    pub fn membrane(level: usize, info: Level, no_data: &[Option<NoData>]) -> Self {
        let mut builder = Self::new(level, info, no_data);
        builder.sealing = true;
        builder
    }

    pub fn push(&mut self, slab: LabelSlab<'_>) {
        let LabelSlab {
            origin,
            shift,
            core,
            extent,
            labels,
            channels,
            truncated,
        } = slab;
        assert!(
            (0..3).all(|axis| shift[axis] + core[axis] <= extent[axis]),
            "a label slab holds its shifted core"
        );
        let volume = extent[0] as usize * extent[1] as usize * extent[2] as usize;
        assert_eq!(
            labels.len(),
            volume,
            "a label slab holds every voxel of its extent"
        );
        assert_eq!(
            channels.len(),
            self.channels,
            "a label slab measures every channel"
        );
        for channel in channels {
            assert_eq!(
                channel.voxel_count(),
                volume,
                "a channel slab covers the label slab"
            );
        }
        for label in truncated {
            self.truncated.insert(*label);
        }
        let mut sealed;
        let labels = match self.sealing {
            true => {
                sealed = vec![0u32; labels.len()];
                crate::close::slab(labels, &mut sealed, extent, self.info, 0..extent[2]);
                sealed.as_slice()
            }
            false => labels,
        };
        self.measure(origin, shift, core, extent, labels, channels);
        let cubes = CubeSet::of(extent, 0.0, labels);
        self.tracer.push(TraceBand::new(
            self.info,
            origin,
            [
                shift[0]..shift[0] + core[0],
                shift[1]..shift[1] + core[1],
                shift[2]..shift[2] + core[2],
            ],
            &cubes,
        ));
    }

    pub fn finish(self) -> Option<SurfaceSet> {
        let Self {
            level,
            info,
            channels,
            objects,
            truncated,
            tracer,
            ..
        } = self;
        let traced = tracer.finish()?;
        let shapes = shapes(&traced.mesh, traced.labels.len());
        let mut measurements = objects
            .into_iter()
            .map(|object| (object.label, object))
            .collect::<HashMap<_, _>>();
        let mut statistics = Vec::with_capacity(traced.labels.len());
        let mut intensities = Vec::with_capacity(traced.labels.len() * channels);
        for (slot, label) in traced.labels.iter().copied().enumerate() {
            let object = measurements
                .remove(&label)
                .unwrap_or_else(|| panic!("a traced label carries measured voxels"));
            assert!(
                object.voxels > 0,
                "a traced label object encloses source voxels"
            );
            let count = object.voxels as f64;
            let centroid = info.voxel_center([
                (object.sum[0] / count) as f32,
                (object.sum[1] / count) as f32,
                (object.sum[2] / count) as f32,
            ]);
            let (low, high) = info.cell_bounds(object.low, object.high.map(|value| value + 1));
            let truncation = if truncated.contains(&label) {
                Truncation::Truncated
            } else {
                Truncation::Complete
            };
            statistics.push(SurfaceStatistics::new(
                object.voxels,
                count * f64::from(info.basis().determinant().abs()),
                traced.areas[slot],
                centroid,
                Bounds::new(low, high),
                shapes[slot],
                truncation,
            ));
            for accumulator in &object.accumulators {
                intensities.push(accumulator.statistics());
            }
        }
        Some(SurfaceSet::new(
            level,
            ObjectIds::placeholder(statistics.len()),
            traced.mesh,
            statistics,
            IntensityTable::new(channels, intensities),
        ))
    }

    fn measure(
        &mut self,
        origin: [u32; 3],
        shift: [u32; 3],
        core: [u32; 3],
        extent: [u32; 3],
        labels: &[u32],
        channels: &[VoxelData],
    ) {
        let width = extent[0] as usize;
        let height = extent[1] as usize;
        let no_data = self.no_data.clone();
        for z in 0..extent[2] {
            for y in 0..extent[1] {
                for x in 0..extent[0] {
                    let slot = x as usize + width * (y as usize + height * z as usize);
                    let label = labels[slot];
                    let outside = (0..3).any(|axis| {
                        let cell = [x, y, z][axis];
                        cell < shift[axis] || cell >= shift[axis] + core[axis]
                    });
                    if label == 0 || outside {
                        continue;
                    }
                    let object = self.object(label, self.channels);
                    let cell = [origin[0] + x, origin[1] + y, origin[2] + z];
                    object.voxels += 1;
                    for (axis, value) in cell.iter().enumerate() {
                        object.sum[axis] += f64::from(*value);
                        object.low[axis] = object.low[axis].min(*value);
                        object.high[axis] = object.high[axis].max(*value);
                    }
                    for (channel, data) in channels.iter().enumerate() {
                        if no_data[channel].is_some_and(|no_data| no_data.holds(data, slot)) {
                            continue;
                        }
                        object.accumulators[channel].push(data.wide_value(slot));
                    }
                }
            }
        }
    }

    fn object(&mut self, label: u32, channels: usize) -> &mut Object {
        let slot = match self.index.get(&label) {
            Some(slot) => *slot,
            None => {
                let slot = self.objects.len();
                self.index.insert(label, slot);
                self.objects.push(Object {
                    label,
                    voxels: 0,
                    sum: [0.0; 3],
                    low: [u32::MAX; 3],
                    high: [0; 3],
                    accumulators: vec![SampleAccumulator::new(); channels],
                });
                slot
            }
        };
        &mut self.objects[slot]
    }
}

fn shapes(mesh: &Mesh, objects: usize) -> Vec<Option<SurfaceShape>> {
    let mut positions = vec![Vec::<[f32; 3]>::new(); objects];
    let mut triangles = vec![Vec::<[u32; 3]>::new(); objects];
    let mut remap = vec![u32::MAX; mesh.vertex_count()];
    for (index, vertex) in mesh.vertices().iter().enumerate() {
        let object = vertex.object() as usize;
        assert!(object < objects, "a mesh vertex names its object");
        remap[index] = positions[object].len() as u32;
        positions[object].push(vertex.position());
    }
    for triangle in mesh.indices().as_chunks::<3>().0 {
        let object = mesh.vertices()[triangle[0] as usize].object() as usize;
        assert!(
            triangle
                .iter()
                .all(|index| mesh.vertices()[*index as usize].object() as usize == object),
            "a label surface triangle belongs to one object"
        );
        triangles[object].push(triangle.map(|index| remap[index as usize]));
    }
    positions
        .iter()
        .zip(&triangles)
        .map(|(positions, triangles)| SurfaceShape::of(positions, triangles))
        .collect()
}

pub fn truncated_objects(
    labels: &[u32],
    origin: [u32; 3],
    shift: [u32; 3],
    core: [u32; 3],
    extent: [u32; 3],
    mut beyond: impl FnMut([u32; 3]) -> bool,
) -> Vec<u32> {
    assert!(
        (0..3).all(|axis| shift[axis] + core[axis] <= extent[axis]),
        "a label slab holds its shifted core"
    );
    assert_eq!(
        labels.len(),
        extent
            .iter()
            .map(|value| *value as usize)
            .product::<usize>(),
        "a label slab holds every voxel of its extent"
    );
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let mut objects = Vec::new();
    for z in shift[2]..shift[2] + core[2] {
        for y in shift[1]..shift[1] + core[1] {
            for x in shift[0]..shift[0] + core[0] {
                let label = labels[x as usize + width * (y as usize + height * z as usize)];
                if label == 0 {
                    continue;
                }
                let cell = [origin[0] + x, origin[1] + y, origin[2] + z];
                let open = NEIGHBOURS.iter().any(|offset| {
                    let mut neighbour = [0u32; 3];
                    for axis in 0..3 {
                        let value = i64::from(cell[axis]) + offset[axis];
                        match u32::try_from(value) {
                            Ok(value) => neighbour[axis] = value,
                            Err(_) => return true,
                        }
                    }
                    beyond(neighbour)
                });
                if open {
                    objects.push(label);
                }
            }
        }
    }
    objects.sort_unstable();
    objects.dedup();
    objects
}
