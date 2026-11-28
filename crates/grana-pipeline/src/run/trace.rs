use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_analysis::{TraceBand, TraceVoxel, Tracer};
use grana_object::{
    IntensityTable, ObjectId, ObjectIds, SurfaceSet, SurfaceStatistics, Truncation,
};
use grana_scene::Drifts;
use grana_store::SpillStore;
use grana_volume::{ChannelInfo, Level, VoxelData, VoxelFormat};
use grana_warp::Warp;
use rayon::prelude::*;

use crate::channels::Channels;

pub enum SurfaceEvent {
    Progress { done: usize, total: usize },
    Occupancy { planes: Vec<u64> },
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
    occupancy: Option<Arc<[u64]>>,
}

impl TraceRequest {
    pub fn new(
        channel: usize,
        time: u32,
        level: Level,
        drifts: Drifts,
        store: Arc<SpillStore>,
        occupancy: Option<Arc<[u64]>>,
    ) -> Self {
        Self {
            channel,
            time,
            level,
            drifts,
            store,
            occupancy,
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
    let occupancy = request
        .occupancy
        .as_ref()
        .filter(|planes| planes.len() == dims[2] as usize)
        .map(Arc::clone);
    let read = |z: u32| -> Result<VoxelData, String> {
        let ranges: [Range<u32>; 3] = [
            0..dims[0],
            0..dims[1],
            z.saturating_sub(1)..(z + band + 1).min(dims[2]),
        ];
        match occupancy.as_ref() {
            Some(planes) => read_sparse(
                Sparse {
                    reader,
                    time: request.time,
                    channel: request.channel,
                    warp,
                    info,
                    background,
                    occupancy: planes,
                },
                &ranges,
            ),
            None => reader
                .read_region(request.time, 0, request.channel, &ranges, warp)
                .map_err(|error| error.to_string()),
        }
    };
    let mut tracer = Tracer::new();
    let mut voxels = LabelVoxels::new(dims[2]);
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
                    || voxels.push(&data, span, low, zspan, background, occupancy.as_deref()),
                )
            },
            || match top < dims[2] {
                true => read(top).map(Some),
                false => Ok(None),
            },
        );
        let fetched = fetched?;
        done += 1;
        sink(SurfaceEvent::Occupancy {
            planes: voxels.occupancy(),
        });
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

struct Sparse<'a> {
    reader: &'a Channels,
    time: u32,
    channel: usize,
    warp: &'a Warp,
    info: &'a ChannelInfo,
    background: f32,
    occupancy: &'a [u64],
}

fn read_sparse(sparse: Sparse<'_>, ranges: &[Range<u32>; 3]) -> Result<VoxelData, String> {
    let Sparse {
        reader,
        time,
        channel,
        warp,
        info,
        background,
        occupancy,
    } = sparse;
    let width = (ranges[0].end - ranges[0].start) as usize;
    let height = (ranges[1].end - ranges[1].start) as usize;
    let depth = (ranges[2].end - ranges[2].start) as usize;
    let plane = width * height;
    let mut out = trace_fill(info.format(), plane * depth, background);
    let mut spans = Vec::new();
    let mut open: Option<Range<u32>> = None;
    for z in ranges[2].clone() {
        if occupancy[z as usize] == 0 {
            if let Some(span) = open.take() {
                spans.push(span);
            }
        } else {
            match open.as_mut() {
                Some(span) => span.end = z + 1,
                None => open = Some(z..z + 1),
            }
        }
    }
    if let Some(span) = open.take() {
        spans.push(span);
    }
    let fetched = spans
        .into_par_iter()
        .map(|span| {
            let ranges = [ranges[0].clone(), ranges[1].clone(), span.clone()];
            reader
                .read_region(time, 0, channel, &ranges, warp)
                .map(|data| (span, data))
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    for (span, data) in fetched {
        let offset = (span.start - ranges[2].start) as usize * plane;
        copy_span(&mut out, &data, offset);
    }
    Ok(out)
}

fn trace_fill(format: VoxelFormat, count: usize, background: f32) -> VoxelData {
    match format {
        VoxelFormat::U8 => VoxelData::U8(vec![<u8 as TraceVoxel>::background(background); count]),
        VoxelFormat::U16 => {
            VoxelData::U16(vec![<u16 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::U32 => {
            VoxelData::U32(vec![<u32 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::U64 => {
            VoxelData::U64(vec![<u64 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::I8 => VoxelData::I8(vec![<i8 as TraceVoxel>::background(background); count]),
        VoxelFormat::I16 => {
            VoxelData::I16(vec![<i16 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::I32 => {
            VoxelData::I32(vec![<i32 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::I64 => {
            VoxelData::I64(vec![<i64 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::F32 => {
            VoxelData::F32(vec![<f32 as TraceVoxel>::background(background); count])
        }
        VoxelFormat::F64 => {
            VoxelData::F64(vec![<f64 as TraceVoxel>::background(background); count])
        }
    }
}

fn copy_span(target: &mut VoxelData, source: &VoxelData, offset: usize) {
    macro_rules! copy {
        ($($variant:ident),*) => {
            match (target, source) {
                $((VoxelData::$variant(target), VoxelData::$variant(source)) => {
                    target[offset..offset + source.len()].copy_from_slice(source);
                },)*
                _ => panic!("a sparse region keeps the format of its volume"),
            }
        };
    }
    copy!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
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

struct LabelVoxels {
    objects: std::collections::HashMap<u32, LabelVoxel>,
    planes: Vec<u64>,
}

impl LabelVoxels {
    fn new(depth: u32) -> Self {
        Self {
            objects: std::collections::HashMap::new(),
            planes: vec![u64::MAX; depth as usize],
        }
    }

    fn occupancy(&self) -> Vec<u64> {
        self.planes.clone()
    }

    fn push(
        &mut self,
        data: &VoxelData,
        span: [u32; 3],
        zbase: u32,
        zspan: Range<u32>,
        background: f32,
        occupancy: Option<&[u64]>,
    ) {
        scan_voxels(data, span, zbase, zspan, background, occupancy, self);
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
    occupancy: Option<&[u64]>,
    voxels: &mut LabelVoxels,
) {
    macro_rules! scan {
        ($($variant:ident),*) => {
            match data {
                $(VoxelData::$variant(values) => scan_values(values, span, zbase, zspan.clone(), background, occupancy, voxels),)*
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
    occupancy: Option<&[u64]>,
    voxels: &mut LabelVoxels,
) {
    let empty = L::background(background);
    let width = span[0] as usize;
    let height = span[1] as usize;
    for z in zspan {
        let absolute = zbase + z;
        voxels.planes[absolute as usize] = 0;
        if occupancy.is_some_and(|planes| planes[absolute as usize] == 0) {
            continue;
        }
        for y in 0..span[1] {
            let base = z as usize * width * height + y as usize * width;
            for (x, value) in values[base..base + width].iter().enumerate() {
                if *value == empty {
                    continue;
                }
                let label = value.label();
                if label != 0 {
                    let cell_x = x * 8 / width;
                    let cell_y = y as usize * 8 / height;
                    voxels.planes[absolute as usize] |= 1u64 << (cell_y * 8 + cell_x);
                    voxels
                        .objects
                        .entry(label)
                        .or_default()
                        .add([x as u32, y, absolute]);
                }
            }
        }
    }
}
