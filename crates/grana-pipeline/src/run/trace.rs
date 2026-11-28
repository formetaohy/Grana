use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_analysis::{TraceBand, TraceVoxel, Tracer};
use grana_object::{
    IntensityTable, ObjectId, ObjectIds, SurfaceSet, SurfaceStatistics, Truncation,
};
use grana_scene::Drifts;
use grana_store::SpillStore;
use grana_volume::{Level, VoxelData};
use grana_warp::Warp;

use crate::channels::Channels;

pub enum SurfaceEvent {
    Progress { done: usize, total: usize },
    Surface { set: SurfaceSet },
}

const BAND: u32 = 48;
const BAND_BYTES: u64 = 256 << 20;

pub struct TraceRequest {
    channel: usize,
    time: u32,
    level: Level,
    drifts: Drifts,
    store: Arc<SpillStore>,
}

impl TraceRequest {
    pub fn new(
        channel: usize,
        time: u32,
        level: Level,
        drifts: Drifts,
        store: Arc<SpillStore>,
    ) -> Self {
        Self {
            channel,
            time,
            level,
            drifts,
            store,
        }
    }

    pub fn channel(&self) -> usize {
        self.channel
    }

    pub fn time(&self) -> u32 {
        self.time
    }
}

pub fn trace(
    reader: &Channels,
    request: TraceRequest,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(SurfaceEvent),
) -> Result<(), String> {
    let pyramid = reader.pyramid();
    let level = request.level;
    let info = pyramid
        .channels()
        .get(request.channel)
        .ok_or_else(|| format!("the dataset holds no channel {}", request.channel + 1))?;
    let extent = level.extent();
    let dims = [extent.x(), extent.y(), extent.z()];
    if dims.contains(&0) {
        return Err("the dataset holds no voxel to trace a surface from".to_string());
    }
    let plane = u64::from(dims[0]) * u64::from(dims[1]) * info.format().bytes() as u64;
    let band = ((BAND_BYTES / plane.max(1)).max(1) as u32).min(BAND);
    let bands = dims[2].div_ceil(band) as usize;
    sink(SurfaceEvent::Progress {
        done: 0,
        total: bands,
    });
    let warp: &Warp = request.drifts.warp(request.channel, request.time);
    let background = info.statistics().background();
    let read = |z: u32| -> Result<VoxelData, String> {
        let ranges: [Range<u32>; 3] = [
            0..dims[0],
            0..dims[1],
            z.saturating_sub(1)..(z + band + 1).min(dims[2]),
        ];
        reader
            .read_region(request.time, 0, request.channel, &ranges, warp)
            .map_err(|error| error.to_string())
    };
    let mut tracer = Tracer::new();
    let mut voxels = LabelVoxels::default();
    let mut done = 0usize;
    let mut z = 0u32;
    let mut data = read(z)?;
    while z < dims[2] {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let top = (z + band).min(dims[2]);
        let low = z.saturating_sub(1);
        let span = [dims[0], dims[1], (top + 1).min(dims[2]) - low];
        let first = z - low;
        let last = (top - low).min(span[2] - 1);
        let cells = [0..span[0] - 1, 0..span[1] - 1, first..last];
        let zspan = (z - low)..(top - low);
        let (((), ()), fetched) = rayon::join(
            || {
                rayon::join(
                    || {
                        tracer.push(TraceBand::new(
                            level,
                            [0, 0, low],
                            span,
                            cells,
                            &data,
                            background,
                        ))
                    },
                    || voxels.push(&data, span, low, zspan, background),
                )
            },
            || match top < dims[2] {
                true => read(top).map(Some),
                false => Ok(None),
            },
        );
        let fetched = fetched?;
        done += 1;
        sink(SurfaceEvent::Progress { done, total: bands });
        match fetched {
            Some(next) => {
                z = top;
                data = next;
            }
            None => break,
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let Some(traced) = tracer.finish() else {
        return Ok(());
    };
    let objects = traced
        .labels
        .iter()
        .zip(&traced.volumes)
        .zip(&traced.areas)
        .map(|((label, volume), area)| {
            let voxels = voxels
                .get(*label)
                .unwrap_or_else(|| panic!("a traced label names at least one source voxel"));
            voxels.statistics(level, *volume, *area)
        })
        .collect::<Vec<_>>();
    let ids = ObjectIds::new(
        traced
            .labels
            .iter()
            .map(|label| ObjectId::new(*label))
            .collect::<Vec<_>>(),
    );
    let intensities = IntensityTable::new(
        pyramid.channel_count(),
        vec![None; objects.len() * pyramid.channel_count()],
    );
    let set = SurfaceSet::paged(0, ids, &request.store, traced.mesh, objects, intensities)
        .map_err(|error| error.to_string())?;
    sink(SurfaceEvent::Surface { set });
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct LabelVoxel {
    count: u64,
    sum: [f64; 3],
    low: [u32; 3],
    high: [u32; 3],
}

impl LabelVoxel {
    fn add(&mut self, voxel: [u32; 3]) {
        if self.count == 0 {
            self.low = voxel;
            self.high = voxel;
        } else {
            for axis in 0..3 {
                self.low[axis] = self.low[axis].min(voxel[axis]);
                self.high[axis] = self.high[axis].max(voxel[axis]);
            }
        }
        self.count += 1;
        for axis in 0..3 {
            self.sum[axis] += f64::from(voxel[axis]);
        }
    }

    fn statistics(&self, level: Level, volume: f64, area: f64) -> SurfaceStatistics {
        assert!(self.count > 0, "a traced object encloses source voxels");
        let count = self.count as f64;
        let centroid = level.voxel_center([0, 1, 2].map(|axis| (self.sum[axis] / count) as f32));
        let high = self.high.map(|value| value + 1);
        let (low, high) = level.cell_bounds(self.low, high);
        SurfaceStatistics::new(
            self.count,
            volume,
            area,
            centroid,
            grana_geometry::Bounds::new(low, high),
            None,
            Truncation::Complete,
        )
    }
}

#[derive(Default)]
struct LabelVoxels {
    objects: std::collections::HashMap<u32, LabelVoxel>,
}

impl LabelVoxels {
    fn push(
        &mut self,
        data: &VoxelData,
        span: [u32; 3],
        zbase: u32,
        zspan: Range<u32>,
        background: f32,
    ) {
        scan_voxels(data, span, zbase, zspan, background, self);
    }

    fn get(&self, label: u32) -> Option<&LabelVoxel> {
        self.objects.get(&label)
    }
}

fn scan_voxels(
    data: &VoxelData,
    span: [u32; 3],
    zbase: u32,
    zspan: Range<u32>,
    background: f32,
    voxels: &mut LabelVoxels,
) {
    macro_rules! scan {
        ($($variant:ident),*) => {
            match data {
                $(VoxelData::$variant(values) => scan_values(values, span, zbase, zspan.clone(), background, voxels),)*
            }
        };
    }
    scan!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

fn scan_values<L: TraceVoxel>(
    values: &[L],
    span: [u32; 3],
    zbase: u32,
    zspan: Range<u32>,
    background: f32,
    voxels: &mut LabelVoxels,
) {
    let empty = L::background(background);
    let width = span[0] as usize;
    let height = span[1] as usize;
    for z in zspan {
        for y in 0..span[1] {
            let base = z as usize * width * height + y as usize * width;
            for (x, value) in values[base..base + width].iter().enumerate() {
                if *value == empty {
                    continue;
                }
                let label = value.label();
                if label != 0 {
                    voxels
                        .objects
                        .entry(label)
                        .or_default()
                        .add([x as u32, y, zbase + z]);
                }
            }
        }
    }
}
