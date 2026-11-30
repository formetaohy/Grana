use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_analysis::{
    CUBE, CubeSet, Cubes, PAD, TraceBand, TraceVoxel, Tracer, offset, trace_halo,
};
use grana_object::{
    IntensityTable, ObjectId, ObjectIds, SampleAccumulator, SampleStatistics, SurfaceSet,
    SurfaceStatistics, Truncation,
};
use grana_scene::Drifts;
use grana_store::SpillStore;
use grana_volume::{Level, NoData, VoxelData, VoxelValue};
use rayon::prelude::*;

use crate::channels::Channels;

pub enum SurfaceEvent {
    Progress { done: usize, total: usize },
    Occupancy { planes: Vec<u8> },
    Surface { set: SurfaceSet },
}

const BAND: u32 = 48;
const BAND_BYTES: u64 = 256 << 20;
const READ_BYTES: u64 = 32 << 20;

pub struct TraceRequest {
    channel: usize,
    time: u32,
    level: Level,
    drifts: Drifts,
    store: Arc<SpillStore>,
    occupancy: Option<Arc<[u8]>>,
}

impl TraceRequest {
    pub fn new(
        channel: usize,
        time: u32,
        level: Level,
        drifts: Drifts,
        store: Arc<SpillStore>,
        occupancy: Option<Arc<[u8]>>,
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
    let format = info.format();
    let plane = u64::from(dims[0]) * u64::from(dims[1]) * format.bytes() as u64;
    let widest_intensity = pyramid
        .channels()
        .iter()
        .enumerate()
        .filter(|(channel, _)| *channel != request.channel)
        .map(|(_, channel)| {
            u64::from(dims[0]) * u64::from(dims[1]) * channel.format().bytes() as u64
        })
        .max()
        .unwrap_or(0);
    let concurrent_intensity = channels.saturating_sub(1).min(2) as u64;
    let padded = u64::from(PAD) * u64::from(PAD) * u64::from(PAD);
    let core = u64::from(CUBE) * u64::from(CUBE) * u64::from(CUBE);
    let labels_plane = u64::from(dims[0]) * u64::from(dims[1]) * size_of::<u32>() as u64;
    let cube_plane = labels_plane * padded / core;
    let intensity_total = widest_intensity * concurrent_intensity;
    let halo = trace_halo(level);
    let fixed = 4 * u64::from(halo) * cube_plane + intensity_total;
    let budget = 2 * BAND_BYTES;
    let band =
        (budget.saturating_sub(fixed) / (2 * cube_plane.max(1))).clamp(1, u64::from(BAND)) as u32;
    let windows = (READ_BYTES / plane.max(1)).clamp(1, u64::from(band)) as u32;
    let hint = request
        .occupancy
        .as_ref()
        .filter(|planes| planes.len() == dims[2] as usize)
        .map(Arc::clone);
    let no_data = reader.no_data();
    assert_eq!(
        no_data.len(),
        channels,
        "every measured channel declares its no-data semantics"
    );
    let source = Reader {
        reader,
        drifts: &request.drifts,
        time: request.time,
        dims,
        windows,
        level,
        hint: hint.as_deref(),
    };
    let read = |z: u32| {
        let (low, _, high) = band_bounds(z, band, halo, dims[2]);
        read_band(&source, request.channel, low, high)
    };
    let intensity_channels = (0..channels)
        .filter(|channel| *channel != request.channel)
        .collect::<Vec<_>>();
    let bands = dims[2].div_ceil(band) as usize;
    sink(SurfaceEvent::Progress {
        done: 0,
        total: bands,
    });
    let mut tracer = Tracer::new();
    let mut voxels = LabelVoxels::new(dims[2], channels);
    let mut following = Some(read(0)?);
    let mut done = 0usize;
    let mut z = 0u32;
    while z < dims[2] {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (low, top, high) = band_bounds(z, band, halo, dims[2]);
        let span = high - low;
        let cubes = following
            .take()
            .expect("a band is read before it is traced");
        let cells = [
            0..dims[0] - 1,
            0..dims[1] - 1,
            (z - low)..((top - low).min(span - 1)),
        ];
        let window = ScanWindow {
            zbase: low,
            span: cells[2].clone(),
        };
        let (((), ()), fetched) = rayon::join(
            || {
                rayon::join(
                    || tracer.push(TraceBand::new(level, [0, 0, low], cells, &cubes)),
                    || {
                        scan(
                            &cubes,
                            request.channel,
                            no_data[request.channel],
                            &window,
                            &mut voxels,
                        );
                    },
                )
            },
            || match top < dims[2] {
                true => read(top).map(Some),
                false => Ok(None),
            },
        );
        following = fetched?;
        for channel in intensity_channels.iter().copied() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            measure(
                &cubes,
                &source,
                channel,
                no_data[channel],
                &window,
                &mut voxels,
            )?;
        }
        done += 1;
        sink(SurfaceEvent::Occupancy {
            planes: voxels.occupancy(),
        });
        sink(SurfaceEvent::Progress { done, total: bands });
        match following {
            Some(_) => z = top,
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

fn band_bounds(z: u32, band: u32, halo: u32, depth: u32) -> (u32, u32, u32) {
    let top = z.saturating_add(band).min(depth);
    let low = z.saturating_sub(halo);
    let high = top.saturating_add(halo).min(depth);
    (low, top, high)
}

struct Reader<'a> {
    reader: &'a Channels,
    drifts: &'a Drifts,
    time: u32,
    dims: [u32; 3],
    windows: u32,
    level: Level,
    hint: Option<&'a [u8]>,
}

impl Reader<'_> {
    fn read(&self, channel: usize, z: Range<u32>) -> Result<VoxelData, String> {
        let warps = self
            .drifts
            .warps(self.time, self.reader.pyramid().channel_count());
        let ranges = [0..self.dims[0], 0..self.dims[1], z];
        self.reader
            .read_region(self.time, 0, channel, &ranges, &warps)
            .map_err(|error| error.to_string())
    }
}

fn runs(hint: Option<&[u8]>, window: Range<u32>) -> Vec<Range<u32>> {
    let Some(hint) = hint else {
        return vec![window];
    };
    let mut runs = Vec::new();
    let mut open: Option<Range<u32>> = None;
    for z in window {
        match hint[z as usize] {
            0 => {
                if let Some(run) = open.take() {
                    runs.push(run);
                }
            }
            _ => match open.as_mut() {
                Some(run) => run.end = z + 1,
                None => open = Some(z..z + 1),
            },
        }
    }
    runs.extend(open);
    runs
}

fn read_band(source: &Reader<'_>, channel: usize, low: u32, high: u32) -> Result<Cubes, String> {
    let width = source.dims[0];
    let height = source.dims[1];
    let plane = width as usize * height as usize;
    let mut set = CubeSet::<u32>::new([width, height, high - low], 0.0);
    let mut stream = grana_analysis::CloseStream::new(width, height, source.level);
    let zeros = vec![0u32; plane];
    let mut z = low;
    while z < high {
        let end = z.saturating_add(source.windows).min(high);
        let fetched = runs(source.hint, z..end)
            .into_par_iter()
            .map(|run| source.read(channel, run.clone()).map(|data| (run, data)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut fetched = fetched.into_iter().peekable();
        let mut cursor = z;
        while cursor < end {
            while let Some((run, _)) = fetched.peek() {
                if run.end <= cursor {
                    fetched.next();
                } else {
                    break;
                }
            }
            let plane_u32;
            let labels: &[u32] = match fetched.peek() {
                Some((run, data)) if run.start <= cursor => {
                    plane_u32 = plane_labels(data, plane, (cursor - run.start) as usize);
                    &plane_u32
                }
                _ => &zeros,
            };
            stream.push(cursor, labels);
            while let Some((zc, closed)) = stream.pop() {
                set.fill(zc - low, &closed);
            }
            cursor += 1;
        }
        z = end;
    }
    for (zc, closed) in stream.finish() {
        set.fill(zc - low, &closed);
    }
    Ok(Cubes::U32(set))
}

fn plane_labels(data: &VoxelData, plane: usize, at: usize) -> Vec<u32> {
    assert_eq!(
        data.voxel_count() % plane,
        0,
        "a read run holds whole planes of its row"
    );
    macro_rules! labels {
        ($($variant:ident),*) => {
            match data {
                $(VoxelData::$variant(values) => {
                    values[at * plane..(at + 1) * plane]
                        .iter()
                        .map(|value| value.label())
                        .collect()
                })*
            }
        };
    }
    labels!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
}

fn for_each_plane_voxel<L: TraceVoxel>(
    cubes: &CubeSet<L>,
    z: u32,
    mut visit: impl FnMut([u32; 2], L),
) {
    let extent = cubes.extent();
    let background = cubes.background();
    let rows = extent[1].div_ceil(CUBE);
    let columns = extent[0].div_ceil(CUBE);
    let layer = z / CUBE;
    let local = z % CUBE;
    let mut held = vec![None; columns as usize];
    for row in 0..rows {
        let mut empty = true;
        for column in 0..columns {
            let cube = cubes.core([column, row, layer]);
            empty &= cube.is_none();
            held[column as usize] = cube;
        }
        if empty {
            continue;
        }
        let first_y = row * CUBE;
        let last_y = first_y.saturating_add(CUBE).min(extent[1]);
        for y in first_y..last_y {
            let base = offset([0, y - first_y, local]);
            for (column, held) in held.iter().enumerate() {
                let Some(values) = held else {
                    continue;
                };
                let first_x = column as u32 * CUBE;
                let last_x = first_x.saturating_add(CUBE).min(extent[0]);
                for x in first_x..last_x {
                    let value = values[base + (x - first_x) as usize];
                    if value != background {
                        visit([x, y], value);
                    }
                }
            }
        }
    }
}

fn scan(
    cubes: &Cubes,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) {
    macro_rules! scan {
        ($($variant:ident),*) => {
            match cubes {
                $(Cubes::$variant(set) => scan_set(set, channel, no_data, window, voxels),)*
            }
        };
    }
    scan!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
}

fn scan_set<L: TraceVoxel>(
    cubes: &CubeSet<L>,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) {
    for z in window.span.clone() {
        let absolute = window.zbase + z;
        for_each_plane_voxel(cubes, z, |[x, y], value| {
            let sample = match no_data {
                Some(no_data) if VoxelValue::is_no_data(value, no_data) => None,
                _ => Some(value.to_f64()),
            };
            if voxels.geometry(value.label(), [x, y, absolute], channel, sample) {
                voxels.mark(absolute);
            }
        });
    }
}

fn measure(
    cubes: &Cubes,
    source: &Reader<'_>,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) -> Result<(), String> {
    macro_rules! measure {
        ($($variant:ident),*) => {
            match cubes {
                $(Cubes::$variant(set) => measure_set(set, source, channel, no_data, window, voxels),)*
            }
        };
    }
    measure!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
}

fn measure_set<L: TraceVoxel>(
    cubes: &CubeSet<L>,
    source: &Reader<'_>,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) -> Result<(), String> {
    let extent = cubes.extent();
    let plane = extent[0] as usize * extent[1] as usize;
    let scope = (window.zbase + window.span.start)..(window.zbase + window.span.end);
    let mut z = scope.start;
    while z < scope.end {
        let end = z.saturating_add(source.windows).min(scope.end);
        for run in runs(source.hint, z..end) {
            let start = run.start;
            let data = source.read(channel, run)?;
            for at in start..(start + (data.voxel_count() / plane) as u32) {
                let local = at - window.zbase;
                let base = (at - start) as usize * plane;
                for_each_plane_voxel(cubes, local, |[x, y], value| {
                    let label = value.label();
                    if label == 0 {
                        return;
                    }
                    let slot = base + y as usize * extent[0] as usize + x as usize;
                    let sample = match no_data {
                        Some(no_data) if no_data.holds(&data, slot) => None,
                        _ => Some(data.wide_value(slot)),
                    };
                    voxels.sample(label, channel, sample);
                });
            }
        }
        z = end;
    }
    Ok(())
}

struct ScanWindow {
    zbase: u32,
    span: Range<u32>,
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
    planes: Vec<u8>,
    channels: usize,
}

impl LabelVoxels {
    fn new(depth: u32, channels: usize) -> Self {
        Self {
            objects: std::collections::HashMap::new(),
            planes: vec![0; depth as usize],
            channels,
        }
    }

    fn occupancy(&self) -> Vec<u8> {
        self.planes.clone()
    }

    fn mark(&mut self, plane: u32) {
        self.planes[plane as usize] = 1;
    }

    fn geometry(
        &mut self,
        label: u32,
        position: [u32; 3],
        channel: usize,
        sample: Option<f64>,
    ) -> bool {
        if label == 0 {
            return false;
        }
        let channels = self.channels;
        let object = self
            .objects
            .entry(label)
            .or_insert_with(|| LabelVoxel::new(channels));
        object.add(position);
        if let Some(sample) = sample {
            object.accumulators[channel].push(sample);
        }
        true
    }

    fn sample(&mut self, label: u32, channel: usize, sample: Option<f64>) {
        let channels = self.channels;
        let object = self
            .objects
            .entry(label)
            .or_insert_with(|| LabelVoxel::new(channels));
        if let Some(sample) = sample {
            object.accumulators[channel].push(sample);
        }
    }

    fn get(&self, label: u32) -> Option<&LabelVoxel> {
        self.objects.get(&label)
    }
}
