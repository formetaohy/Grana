use grana_base::sync::Cancel;
use std::ops::Range;
use std::sync::Arc;

use grana_analysis::{
    CLOSE_HALO, CUBE, CubeSet, PAD, TraceBand, TraceVoxel, Tracer, close_slab, offset, trace_halo,
};
use grana_core::{Level, NoData, VoxelData, VoxelValue};
use grana_geometry::{Bounds, SurfaceShape};
use grana_object::{
    IntensityTable, ObjectId, ObjectIds, Occupancy, SampleAccumulator, SampleStatistics,
    SurfaceMeasure, SurfaceSet, SurfaceStatistics, Truncation,
};
use grana_scene::Drifts;
use grana_store::SpillStore;
use rayon::prelude::*;

use crate::channels::Channels;
use crate::surface::occupancy;
use grana_base::fault::Fault;

pub enum SurfaceEvent {
    Progress { done: usize, total: usize },
    Occupancy { planes: Vec<u8> },
    Surface { set: Box<SurfaceSet> },
}

const BAND: u32 = 48;
const WINDOW_BYTES: u64 = 1 << 30;
const SLAB_BYTES: u64 = 256 << 20;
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
    cancel: &Cancel,
    sink: &mut dyn FnMut(SurfaceEvent),
) -> Result<(), Fault> {
    let pyramid = reader.pyramid();
    let level = request.level;
    let info = pyramid
        .channels()
        .get(request.channel)
        .ok_or(Fault::ChannelMissing {
            channel: request.channel + 1,
        })?;
    let extent = level.extent();
    let dims = [extent.x(), extent.y(), extent.z()];
    if dims.contains(&0) {
        return Err(Fault::NoVoxelTrace);
    }
    let channels = pyramid.channel_count();
    let format = info.format();
    let plane = u64::from(dims[0]) * u64::from(dims[1]) * format.bytes() as u64;
    let padded = u64::from(PAD) * u64::from(PAD) * u64::from(PAD);
    let core = u64::from(CUBE) * u64::from(CUBE) * u64::from(CUBE);
    let label_plane = u64::from(dims[0]) * u64::from(dims[1]) * size_of::<u32>() as u64;
    let cube_plane = label_plane * padded / core;
    let halo = trace_halo();
    let room = u32::try_from(WINDOW_BYTES / cube_plane.max(1))
        .unwrap_or(u32::MAX)
        .max(1);
    let least = (2 * halo).min(BAND);
    let band = room.saturating_sub(2 * halo).clamp(least, BAND);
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
        cancel,
    };
    let intensity_channels = (0..channels)
        .filter(|channel| *channel != request.channel)
        .collect::<Vec<_>>();
    let bands = dims[2].div_ceil(band) as usize;
    sink(SurfaceEvent::Progress {
        done: 0,
        total: bands,
    });
    let mut closing = Closing::new(source, request.channel);
    let mut tracer = Tracer::new();
    let mut voxels = LabelVoxels::new(dims, channels);
    let mut done = 0usize;
    let mut z = 0u32;
    while z < dims[2] {
        if cancel.cancelled() {
            return Ok(());
        }
        let (top, reach) = band_reach(z, band, halo, dims[2]);
        closing.advance(reach)?;
        let cells = [0..dims[0] - 1, 0..dims[1] - 1, z..top];
        let window = ScanWindow {
            span: cells[2].clone(),
        };
        let cubes = closing.cubes();
        rayon::join(
            || tracer.push(TraceBand::new(level, [0, 0, 0], cells, cubes)),
            || {
                scan(
                    cubes,
                    request.channel,
                    no_data[request.channel],
                    &window,
                    &mut voxels,
                )
            },
        );
        for channel in intensity_channels.iter().copied() {
            if cancel.cancelled() {
                return Ok(());
            }
            let cubes = closing.cubes();
            measure(
                cubes,
                &closing.source,
                channel,
                no_data[channel],
                &window,
                &mut voxels,
            )?;
        }
        done += 1;
        sink(SurfaceEvent::Occupancy {
            planes: voxels.occupancy(top),
        });
        sink(SurfaceEvent::Progress { done, total: bands });
        closing.release(top.saturating_sub(halo));
        z = top;
    }
    if cancel.cancelled() {
        return Ok(());
    }
    let Some(traced) = tracer.finish() else {
        return Ok(());
    };
    let mut objects = Vec::with_capacity(traced.labels.len());
    let mut measured = Vec::with_capacity(traced.labels.len() * channels);
    let shapes = traced.shapes();
    for (slot, label) in traced.labels.iter().enumerate() {
        let voxels = voxels
            .get(*label)
            .unwrap_or_else(|| panic!("a traced label names at least one source voxel"));
        let surface = SurfaceMeasure::new(traced.areas[slot], traced.volumes[slot]);
        objects.push(voxels.statistics(level, surface, shapes[slot]));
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
        .map_err(|error| Fault::external(error.to_string()))?;
    sink(SurfaceEvent::Surface { set: Box::new(set) });
    Ok(())
}

fn band_reach(z: u32, band: u32, halo: u32, depth: u32) -> (u32, u32) {
    let top = z.saturating_add(band).min(depth);
    (top, top.saturating_add(halo).min(depth))
}

struct Reader<'a> {
    reader: &'a Channels,
    drifts: &'a Drifts,
    time: u32,
    dims: [u32; 3],
    windows: u32,
    level: Level,
    hint: Option<&'a [u8]>,
    cancel: &'a Cancel,
}

impl Reader<'_> {
    fn read(&self, channel: usize, z: Range<u32>) -> Result<VoxelData, Fault> {
        let warps = self
            .drifts
            .warps(self.time, self.reader.pyramid().channel_count());
        let ranges = [0..self.dims[0], 0..self.dims[1], z];
        self.reader
            .read_region(self.time, 0, channel, &ranges, &warps, self.cancel)
            .map_err(|error| Fault::external(error.to_string()))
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
            occupancy::EMPTY => {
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

struct Closing<'a> {
    source: Reader<'a>,
    channel: usize,
    level: Level,
    chunk: u32,
    cubes: CubeSet<u32>,
    planes: Vec<u32>,
    sealed: Vec<u32>,
    raw_from: u32,
    raw_to: u32,
    closed: u32,
}

impl<'a> Closing<'a> {
    fn new(source: Reader<'a>, channel: usize) -> Self {
        let level = source.level;
        let slab = source.dims[0] as u64 * source.dims[1] as u64 * size_of::<u32>() as u64;
        let chunk = (SLAB_BYTES / slab.max(1))
            .saturating_sub(2 * u64::from(CLOSE_HALO))
            .max(1) as u32;
        let cubes = CubeSet::new(source.dims, 0.0);
        Self {
            source,
            channel,
            level,
            chunk,
            cubes,
            planes: Vec::new(),
            sealed: Vec::new(),
            raw_from: 0,
            raw_to: 0,
            closed: 0,
        }
    }

    fn cubes(&self) -> &CubeSet<u32> {
        &self.cubes
    }

    fn plane(&self) -> usize {
        self.source.dims[0] as usize * self.source.dims[1] as usize
    }

    fn advance(&mut self, until: u32) -> Result<(), Fault> {
        let depth = self.source.dims[2];
        let until = until.min(depth);
        let plane = self.plane();
        while self.closed < until {
            let last = (self.closed + self.chunk).min(until);
            let low = self.closed.saturating_sub(CLOSE_HALO);
            let high = (last + CLOSE_HALO).min(depth);
            self.hold(low, high)?;
            let span = (last - self.closed) as usize * plane;
            self.sealed.clear();
            self.sealed.resize(span, 0);
            close_slab(
                &self.planes,
                &mut self.sealed,
                [self.source.dims[0], self.source.dims[1], high - low],
                self.level,
                (self.closed - low)..(last - low),
            );
            self.cubes.fill(self.closed, &self.sealed);
            self.closed = last;
        }
        Ok(())
    }

    fn hold(&mut self, low: u32, high: u32) -> Result<(), Fault> {
        let plane = self.plane();
        assert!(
            self.raw_from <= low && low <= self.raw_to && self.raw_to <= high,
            "a closing slab reads forward without rereading the planes it keeps"
        );
        if self.raw_from < low {
            let drop = (low - self.raw_from) as usize * plane;
            self.planes.drain(..drop);
            self.raw_from = low;
        }
        if self.raw_to < high {
            let missing = (high - self.raw_to) as usize;
            self.planes.resize(self.planes.len() + missing * plane, 0);
            let from = self.raw_to;
            self.raw_to = high;
            self.read(from, high)?;
        }
        Ok(())
    }

    fn read(&mut self, from: u32, to: u32) -> Result<(), Fault> {
        let plane = self.plane();
        let batch = self.source.windows.max(1);
        let mut z = from;
        while z < to {
            let end = z.saturating_add(batch).min(to);
            let fetched = (z..end)
                .filter(|at| !self.blank(*at))
                .collect::<Vec<_>>()
                .into_par_iter()
                .map(|at| {
                    self.source
                        .read(self.channel, at..at + 1)
                        .map(|data| (at, data))
                })
                .collect::<Result<Vec<_>, Fault>>()?;
            for (at, data) in fetched {
                let start = (at - self.raw_from) as usize * plane;
                labels_into(&data, &mut self.planes[start..start + plane]);
            }
            z = end;
        }
        Ok(())
    }

    fn blank(&self, plane: u32) -> bool {
        self.source
            .hint
            .is_some_and(|hint| occupancy::empty(hint[plane as usize]))
    }

    fn release(&mut self, below: u32) {
        self.cubes.release(0..below / CUBE);
    }
}

fn labels_into(data: &VoxelData, target: &mut [u32]) {
    macro_rules! labels {
        ($($variant:ident),*) => {
            match data {
                $(VoxelData::$variant(values) => {
                    assert_eq!(
                        values.len(),
                        target.len(),
                        "a read run labels every voxel it fetched"
                    );
                    for (slot, value) in target.iter_mut().zip(values) {
                        *slot = value.label();
                    }
                })*
            }
        };
    }
    labels!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64);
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
    cubes: &CubeSet<u32>,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) {
    for z in window.span.clone() {
        for_each_plane_voxel(cubes, z, |[x, y], value| {
            let sample = match no_data {
                Some(no_data) if VoxelValue::is_no_data(value, no_data) => None,
                _ => Some(value.to_f64()),
            };
            if voxels.geometry(value.label(), [x, y, z], channel, sample) {
                voxels.mark(z);
            }
        });
    }
}

fn measure(
    cubes: &CubeSet<u32>,
    source: &Reader<'_>,
    channel: usize,
    no_data: Option<NoData>,
    window: &ScanWindow,
    voxels: &mut LabelVoxels,
) -> Result<(), Fault> {
    let extent = cubes.extent();
    let plane = extent[0] as usize * extent[1] as usize;
    let mut z = window.span.start;
    while z < window.span.end {
        let end = z.saturating_add(source.windows).min(window.span.end);
        for run in runs(source.hint, z..end) {
            let start = run.start;
            let data = source.read(channel, run)?;
            for at in start..(start + (data.voxel_count() / plane) as u32) {
                let base = (at - start) as usize * plane;
                for_each_plane_voxel(cubes, at, |[x, y], value| {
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
    span: Range<u32>,
}

struct LabelVoxel {
    count: u64,
    sum: [f64; 3],
    low: [u32; 3],
    high: [u32; 3],
    truncation: Truncation,
    accumulators: Vec<SampleAccumulator>,
}

impl LabelVoxel {
    fn new(channels: usize) -> Self {
        Self {
            count: 0,
            sum: [0.0; 3],
            low: [u32::MAX; 3],
            high: [0; 3],
            truncation: Truncation::Complete,
            accumulators: vec![SampleAccumulator::new(); channels],
        }
    }

    fn add(&mut self, voxel: [u32; 3], truncation: Truncation) {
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
        if truncation.truncated() {
            self.truncation = Truncation::Truncated;
        }
    }

    fn statistics(
        &self,
        level: Level,
        surface: SurfaceMeasure,
        shape: Option<SurfaceShape>,
    ) -> SurfaceStatistics {
        assert!(self.count > 0, "a traced object encloses source voxels");
        let count = self.count as f64;
        let centroid = level.voxel_center([0, 1, 2].map(|axis| (self.sum[axis] / count) as f32));
        let high = self.high.map(|value| value + 1);
        let (low, high) = level.cell_bounds(self.low, high);
        SurfaceStatistics::new(
            Occupancy::new(
                self.count,
                count * f64::from(level.basis().determinant().abs()),
            ),
            surface,
            centroid,
            Bounds::new(low, high),
            shape,
            self.truncation,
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
    extent: [u32; 3],
}

impl LabelVoxels {
    fn new(extent: [u32; 3], channels: usize) -> Self {
        assert!(
            extent.iter().all(|axis| *axis > 0),
            "a traced volume covers at least one voxel"
        );
        Self {
            objects: std::collections::HashMap::new(),
            planes: vec![0; extent[2] as usize],
            channels,
            extent,
        }
    }

    fn occupancy(&self, traced: u32) -> Vec<u8> {
        let mut planes = self.planes.clone();
        for plane in &mut planes[traced as usize..] {
            *plane = occupancy::UNTRACED;
        }
        planes
    }

    fn mark(&mut self, plane: u32) {
        self.planes[plane as usize] = occupancy::LABELLED;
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
        let truncation = match (0..3)
            .any(|axis| position[axis] == 0 || position[axis] + 1 == self.extent[axis])
        {
            true => Truncation::Truncated,
            false => Truncation::Complete,
        };
        let channels = self.channels;
        let object = self
            .objects
            .entry(label)
            .or_insert_with(|| LabelVoxel::new(channels));
        object.add(position, truncation);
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
