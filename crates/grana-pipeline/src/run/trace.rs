use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_analysis::{Occupancy, TraceBand, TraceVoxel, Tracer};
use grana_object::{
    IntensityTable, ObjectId, ObjectIds, SampleAccumulator, SampleStatistics, SurfaceSet,
    SurfaceStatistics, Truncation,
};
use grana_scene::Drifts;
use grana_store::SpillStore;
use grana_volume::{ChannelInfo, Level, NoData, VoxelData, VoxelFormat};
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
    let channels = pyramid.channel_count();
    let voxels = u64::from(dims[0]) * u64::from(dims[1]);
    let plane = voxels * info.format().bytes() as u64;
    let widest_intensity = pyramid
        .channels()
        .iter()
        .enumerate()
        .filter(|(channel, _)| *channel != request.channel)
        .map(|(_, channel)| voxels * channel.format().bytes() as u64)
        .max()
        .unwrap_or(0);
    let concurrent_intensity = channels.saturating_sub(1).min(2) as u64;
    let resident = 2 * plane + widest_intensity * concurrent_intensity;
    let band = (2 * BAND_BYTES / resident.max(1)).clamp(1, u64::from(BAND)) as u32;
    let bands = dims[2].div_ceil(band) as usize;
    sink(SurfaceEvent::Progress {
        done: 0,
        total: bands,
    });
    let background = info.statistics().background();
    let occupancy = request
        .occupancy
        .as_ref()
        .filter(|planes| planes.len() == dims[2] as usize)
        .map(Arc::clone);
    let read = |z: u32, channel: usize| -> Result<VoxelData, String> {
        let info = pyramid
            .channels()
            .get(channel)
            .ok_or_else(|| format!("the dataset holds no channel {}", channel + 1))?;
        let warp: &Warp = request.drifts.warp(channel, request.time);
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
                    channel,
                    warp,
                    info,
                    background: info.statistics().background(),
                    occupancy: planes,
                },
                &ranges,
            ),
            None => reader
                .read_region(request.time, 0, channel, &ranges, warp)
                .map_err(|error| error.to_string()),
        }
    };
    let mut tracer = Tracer::new();
    let no_data = reader.no_data();
    assert_eq!(
        no_data.len(),
        channels,
        "every measured channel declares its no-data semantics"
    );
    let intensity_channels = (0..channels)
        .filter(|channel| *channel != request.channel)
        .collect::<Vec<_>>();
    let mut voxels = LabelVoxels::new(dims[2], channels);
    let mut done = 0usize;
    let mut z = 0u32;
    let mut data = read(z, request.channel)?;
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
        let window = ScanWindow {
            span,
            zbase: low,
            zspan,
            background,
            occupancy: occupancy
                .as_deref()
                .map(|planes| Occupancy::new(planes, dims[0], dims[1])),
        };
        let measured = |channel: usize| -> Result<VoxelData, String> {
            let values = read(z, channel)?;
            assert_eq!(
                values.voxel_count(),
                data.voxel_count(),
                "an intensity band covers the label band"
            );
            Ok(values)
        };
        let (((), ()), (fetched, intensity)) = rayon::join(
            || {
                rayon::join(
                    || {
                        let band =
                            TraceBand::new(level, [0, 0, low], span, cells, &data, background);
                        tracer.push(match window.occupancy {
                            Some(occupancy) => band.with_occupancy(occupancy),
                            None => band,
                        })
                    },
                    || voxels.push(&data, request.channel, no_data[request.channel], &window),
                )
            },
            || {
                rayon::join(
                    || match top < dims[2] {
                        true => read(top, request.channel).map(Some),
                        false => Ok(None),
                    },
                    || match intensity_channels.first() {
                        Some(channel) => measured(*channel).map(Some),
                        None => Ok(None),
                    },
                )
            },
        );
        let fetched = fetched?;
        let mut intensity = intensity?;
        for (index, channel) in intensity_channels.iter().copied().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let values = intensity
                .take()
                .expect("a measured channel band is prefetched before use");
            let next = intensity_channels.get(index + 1).copied();
            let ((), next_values) = rayon::join(
                || voxels.measure(&data, &values, channel, no_data[channel], &window),
                || match next {
                    Some(channel) => measured(channel).map(Some),
                    None => Ok(None),
                },
            );
            intensity = next_values?;
        }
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
    let mut objects = Vec::with_capacity(traced.labels.len());
    let mut measured = Vec::with_capacity(traced.labels.len() * channels);
    for ((label, volume), area) in traced.labels.iter().zip(&traced.volumes).zip(&traced.areas) {
        let voxels = voxels
            .get(*label)
            .unwrap_or_else(|| panic!("a traced label names at least one source voxel"));
        objects.push(voxels.statistics(level, *volume, *area));
        measured.extend(voxels.intensities());
    }
    let ids = ObjectIds::new(
        traced
            .labels
            .iter()
            .map(|label| ObjectId::new(*label))
            .collect::<Vec<_>>(),
    );
    let intensities = IntensityTable::new(channels, measured);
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
        copy_sparse_span(
            &mut out, &data, offset, width, height, occupancy, span.start,
        );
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

fn copy_sparse_span(
    target: &mut VoxelData,
    source: &VoxelData,
    offset: usize,
    width: usize,
    height: usize,
    occupancy: &[u64],
    zbase: u32,
) {
    macro_rules! copy {
        ($($variant:ident),*) => {
            match (target, source) {
                $((VoxelData::$variant(target), VoxelData::$variant(source)) => {
                    copy_sparse_values(target, source, offset, width, height, occupancy, zbase);
                },)*
                _ => panic!("a sparse region keeps the format of its volume"),
            }
        };
    }
    copy!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

fn copy_sparse_values<T: Copy>(
    target: &mut [T],
    source: &[T],
    offset: usize,
    width: usize,
    height: usize,
    occupancy: &[u64],
    zbase: u32,
) {
    let plane = width * height;
    let view = Occupancy::new(occupancy, width as u32, height as u32);
    for z in 0..source.len() / plane {
        let absolute = zbase + z as u32;
        for tile_y in 0..8 {
            for tile_x in 0..8 {
                if view.tile_empty(tile_x, tile_y, absolute) {
                    continue;
                }
                let x = view.tile_x(tile_x);
                let start = x.start as usize;
                let length = (x.end - x.start) as usize;
                if length == 0 {
                    continue;
                }
                for y in view.tile_y(tile_y) {
                    let at = z * plane + y as usize * width + start;
                    target[offset + at..offset + at + length]
                        .copy_from_slice(&source[at..at + length]);
                }
            }
        }
    }
}
struct LabelVoxel {
    count: u64,
    sum: [f64; 3],
    low: [u32; 3],
    high: [u32; 3],
    accumulators: Vec<SampleAccumulator>,
}

impl LabelVoxel {
    fn new(channels: usize) -> Self {
        Self {
            count: 0,
            sum: [0.0; 3],
            low: [u32::MAX; 3],
            high: [0; 3],
            accumulators: vec![SampleAccumulator::new(); channels],
        }
    }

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

    fn intensities(&self) -> impl Iterator<Item = Option<SampleStatistics>> + '_ {
        self.accumulators
            .iter()
            .map(|accumulator| accumulator.statistics())
    }
}

struct LabelVoxels {
    objects: std::collections::HashMap<u32, LabelVoxel>,
    planes: Vec<u64>,
    channels: usize,
}

impl LabelVoxels {
    fn new(depth: u32, channels: usize) -> Self {
        Self {
            objects: std::collections::HashMap::new(),
            planes: vec![u64::MAX; depth as usize],
            channels,
        }
    }

    fn occupancy(&self) -> Vec<u64> {
        self.planes.clone()
    }

    fn push(
        &mut self,
        data: &VoxelData,
        channel: usize,
        no_data: Option<NoData>,
        window: &ScanWindow<'_>,
    ) {
        scan_voxels(
            data,
            Scan::Geometry {
                data,
                channel,
                no_data,
            },
            window,
            self,
        );
    }

    fn measure(
        &mut self,
        labels: &VoxelData,
        data: &VoxelData,
        channel: usize,
        no_data: Option<NoData>,
        window: &ScanWindow<'_>,
    ) {
        assert_eq!(
            labels.voxel_count(),
            data.voxel_count(),
            "an intensity measurement covers every label voxel"
        );
        scan_voxels(
            labels,
            Scan::Intensity {
                data,
                channel,
                no_data,
            },
            window,
            self,
        );
    }

    fn get(&self, label: u32) -> Option<&LabelVoxel> {
        self.objects.get(&label)
    }
}

struct ScanWindow<'a> {
    span: [u32; 3],
    zbase: u32,
    zspan: Range<u32>,
    background: f32,
    occupancy: Option<Occupancy<'a>>,
}

#[derive(Clone, Copy)]
enum Scan<'a> {
    Geometry {
        data: &'a VoxelData,
        channel: usize,
        no_data: Option<NoData>,
    },
    Intensity {
        data: &'a VoxelData,
        channel: usize,
        no_data: Option<NoData>,
    },
}

struct ScanRow {
    x: Range<u32>,
    base: usize,
    y: u32,
    absolute: u32,
}

struct ScanVoxel {
    x: u32,
    y: u32,
    absolute: u32,
    slot: usize,
}

fn scan_voxels(
    data: &VoxelData,
    scan: Scan<'_>,
    window: &ScanWindow<'_>,
    voxels: &mut LabelVoxels,
) {
    macro_rules! scan_format {
        ($($variant:ident),*) => {
            match data {
                $(VoxelData::$variant(values) => scan_values(values, scan, window, voxels),)*
            }
        };
    }
    scan_format!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

fn scan_values<L: TraceVoxel>(
    values: &[L],
    scan: Scan<'_>,
    window: &ScanWindow<'_>,
    voxels: &mut LabelVoxels,
) {
    let width = window.span[0] as usize;
    let height = window.span[1] as usize;
    for z in window.zspan.clone() {
        let absolute = window.zbase + z;
        if matches!(scan, Scan::Geometry { .. }) {
            voxels.planes[absolute as usize] = 0;
        }
        if window
            .occupancy
            .is_some_and(|planes| planes.plane_empty(absolute))
        {
            continue;
        }
        if let Some(planes) = window.occupancy {
            for tile_y in 0..8 {
                for y in planes.tile_y(tile_y) {
                    let base = z as usize * width * height + y as usize * width;
                    for tile_x in 0..8 {
                        if planes.tile_empty(tile_x, tile_y, absolute) {
                            continue;
                        }
                        scan_row(
                            values,
                            ScanRow {
                                x: planes.tile_x(tile_x),
                                base,
                                y,
                                absolute,
                            },
                            scan,
                            window,
                            voxels,
                        );
                    }
                }
            }
        } else {
            for y in 0..window.span[1] {
                let base = z as usize * width * height + y as usize * width;
                scan_row(
                    values,
                    ScanRow {
                        x: 0..window.span[0],
                        base,
                        y,
                        absolute,
                    },
                    scan,
                    window,
                    voxels,
                );
            }
        }
    }
}

fn scan_row<L: TraceVoxel>(
    values: &[L],
    row: ScanRow,
    scan: Scan<'_>,
    window: &ScanWindow<'_>,
    voxels: &mut LabelVoxels,
) {
    let empty = L::background(window.background);
    let slice = &values[row.base + row.x.start as usize..row.base + row.x.end as usize];
    let (chunks, tail) = slice.as_chunks::<8>();
    for (offset, chunk) in chunks.iter().enumerate() {
        let first = row.x.start as usize + offset * 8;
        if chunk.iter().all(|value| *value == empty) {
            continue;
        }
        for (index, value) in chunk.iter().enumerate() {
            scan_voxel(
                value,
                ScanVoxel {
                    x: (first + index) as u32,
                    y: row.y,
                    absolute: row.absolute,
                    slot: row.base + first + index,
                },
                scan,
                window,
                voxels,
            );
        }
    }
    let first = row.x.end as usize - tail.len();
    if !tail.iter().all(|value| *value == empty) {
        for (index, value) in tail.iter().enumerate() {
            scan_voxel(
                value,
                ScanVoxel {
                    x: (first + index) as u32,
                    y: row.y,
                    absolute: row.absolute,
                    slot: row.base + first + index,
                },
                scan,
                window,
                voxels,
            );
        }
    }
}

fn scan_voxel<L: TraceVoxel>(
    value: &L,
    voxel: ScanVoxel,
    scan: Scan<'_>,
    window: &ScanWindow<'_>,
    voxels: &mut LabelVoxels,
) {
    if *value == L::background(window.background) {
        return;
    }
    let label = value.label();
    if label == 0 {
        return;
    }
    let channels = voxels.channels;
    let object = voxels
        .objects
        .entry(label)
        .or_insert_with(|| LabelVoxel::new(channels));
    match scan {
        Scan::Geometry {
            data,
            channel,
            no_data,
        } => {
            let width = window.span[0] as usize;
            let height = window.span[1] as usize;
            let cell_x = voxel.x as usize * 8 / width;
            let cell_y = voxel.y as usize * 8 / height;
            voxels.planes[voxel.absolute as usize] |= 1u64 << (cell_y * 8 + cell_x);
            object.add([voxel.x, voxel.y, voxel.absolute]);
            if !no_data.is_some_and(|no_data| no_data.holds(data, voxel.slot)) {
                object.accumulators[channel].push(data.value(voxel.slot));
            }
        }
        Scan::Intensity {
            data,
            channel,
            no_data,
        } => {
            if !no_data.is_some_and(|no_data| no_data.holds(data, voxel.slot)) {
                object.accumulators[channel].push(data.value(voxel.slot));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::copy_sparse_values;

    #[test]
    fn sparse_copy_follows_scaled_tile_boundaries() {
        let width = 10;
        let height = 9;
        let plane = width * height;
        let source = (0..plane).map(|value| value as u8).collect::<Vec<_>>();
        for tile in 0..64 {
            let mut target = vec![0; plane];
            copy_sparse_values(&mut target, &source, 0, width, height, &[1u64 << tile], 0);
            for y in 0..height {
                for x in 0..width {
                    let index = y * width + x;
                    let occupied = tile == (y * 8 / height) * 8 + x * 8 / width;
                    let expected = if occupied { source[index] } else { 0 };
                    assert_eq!(target[index], expected, "tile {tile} at {x},{y}");
                }
            }
        }

        let mut target = vec![0; plane];
        copy_sparse_values(&mut target, &source, 0, width, height, &[u64::MAX], 0);
        assert_eq!(target, source);
    }
}
