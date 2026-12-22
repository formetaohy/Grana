use std::ops::Range;

use grana_analysis::distance_field;
use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_core::ChannelInfo;
use grana_measure::profile::{
    DISTANCE_BIN_LIMIT, DistanceBin, DistanceProfile, DistanceSide, DistanceStat,
};
use grana_object::LabelRaster;
use grana_scene::{Drifts, ObjectSource};

use crate::channels::Channels;

pub const OUTER_BINS: usize = 10;

const GRID_VOXEL_LIMIT: u64 = 1 << 26;

#[derive(Clone, Copy, Default)]
struct Accumulator {
    count: u64,
    mean: f64,
    m2: f64,
}

impl Accumulator {
    fn push(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.count += 1;
        let delta = value - self.mean;
        self.mean += delta / self.count as f64;
        self.m2 += delta * (value - self.mean);
    }

    fn finish(self) -> DistanceStat {
        if self.count == 0 {
            return DistanceStat::EMPTY;
        }
        DistanceStat::new(
            self.count,
            self.mean,
            (self.m2 / self.count as f64).max(0.0).sqrt(),
        )
    }
}

struct Bins {
    channels: usize,
    rows: Vec<Vec<Accumulator>>,
}

impl Bins {
    fn new(channels: usize) -> Self {
        Self {
            channels,
            rows: Vec::new(),
        }
    }

    fn push(&mut self, bin: usize, channel: usize, value: f64) {
        if bin >= self.rows.len() {
            self.rows
                .resize_with(bin + 1, || vec![Accumulator::default(); self.channels]);
        }
        self.rows[bin][channel].push(value);
    }

    fn finish(self) -> Vec<DistanceBin> {
        let mut bins = self
            .rows
            .into_iter()
            .map(|row| DistanceBin::new(row.into_iter().map(Accumulator::finish).collect()))
            .collect::<Vec<_>>();
        while bins.len() > 1
            && bins
                .last()
                .is_some_and(|bin| bin.stats().iter().all(|stat| stat.is_empty()))
        {
            bins.pop();
        }
        if bins.is_empty() {
            bins.push(DistanceBin::new(vec![DistanceStat::EMPTY; self.channels]));
        }
        bins
    }
}

pub struct DistanceProfileRequest {
    source: ObjectSource,
    level: usize,
    names: Vec<String>,
    drifts: Drifts,
}

impl DistanceProfileRequest {
    pub fn new(source: ObjectSource, level: usize, names: Vec<String>, drifts: Drifts) -> Self {
        assert!(!names.is_empty(), "a distance profile measures a channel");
        Self {
            source,
            level,
            names,
            drifts,
        }
    }

    pub fn frames(&self) -> u32 {
        self.source.frames()
    }
}

pub fn compute(
    reader: &Channels,
    request: DistanceProfileRequest,
    cancel: &Cancel,
    progress: &mut dyn FnMut(u32, usize, usize),
) -> Result<DistanceProfile, Fault> {
    let DistanceProfileRequest {
        source,
        level,
        names,
        drifts,
    } = request;
    let pyramid = reader.pyramid();
    let info = pyramid.level(level);
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let spacing = info.spacing();
    let spacing = [spacing.x(), spacing.y(), spacing.z()];
    if spacing
        .iter()
        .any(|value| !(value.is_finite() && *value > 0.0))
    {
        return Err(Fault::ProfileVoxelSize);
    }
    let active = [extent.x() > 1, extent.y() > 1, extent.z() > 1];
    let active_width = (0..3)
        .filter(|axis| active[*axis])
        .map(|axis| spacing[axis])
        .fold(f32::INFINITY, f32::min);
    let bin_width = if active_width.is_finite() {
        active_width
    } else {
        spacing.iter().copied().fold(f32::INFINITY, f32::min)
    }
    .max(1.0e-4);
    let half = 0.5 * bin_width;
    let bins = names.len();
    let frames = source.frames();
    let channel_count = pyramid.channel_count();
    let mut inside = Bins::new(bins);
    let mut outside = Bins::new(bins);
    for time in 0..frames {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        if let Some(frame) = source.frame(time)? {
            let objects = frame.object_count();
            if objects > 0 {
                let shape = frame
                    .shape()
                    .map_err(|error| Fault::external(error.to_string()))?;
                let raster = LabelRaster::new(&shape, info);
                let anchors = frame.anchors();
                let warps = drifts.warps(time, channel_count);
                for (object, anchor) in anchors.iter().enumerate().take(objects) {
                    if cancel.cancelled() {
                        return Err(Fault::Cancelled);
                    }
                    let bounds = anchor.bounds();
                    let low = info.voxel_of(bounds.min());
                    let high = info.voxel_of(bounds.max());
                    let mut base_low = [0i64; 3];
                    let mut base_high = [0i64; 3];
                    for axis in 0..3 {
                        if !active[axis] {
                            base_low[axis] = 0;
                            base_high[axis] = 1;
                            continue;
                        }
                        let limit = i64::from(limits[axis]);
                        base_low[axis] = ((low[axis].floor() as i64) - 2).clamp(0, limit);
                        base_high[axis] = ((high[axis].ceil() as i64) + 2).clamp(0, limit);
                    }
                    if (0..3).any(|axis| active[axis] && base_high[axis] <= base_low[axis]) {
                        continue;
                    }
                    let pad: [i64; 3] = std::array::from_fn(|axis| {
                        if active[axis] {
                            ((OUTER_BINS as f32 * bin_width / spacing[axis]).ceil() as i64) + 1
                        } else {
                            0
                        }
                    });
                    let grid_low: [i64; 3] = std::array::from_fn(|axis| base_low[axis] - pad[axis]);
                    let grid_high: [i64; 3] =
                        std::array::from_fn(|axis| base_high[axis] + pad[axis]);
                    let dims: [usize; 3] =
                        std::array::from_fn(|axis| (grid_high[axis] - grid_low[axis]) as usize);
                    let total = dims[0] * dims[1] * dims[2];
                    if total as u64 > GRID_VOXEL_LIMIT {
                        return Err(Fault::DistanceProfileMemory {
                            voxels: total as u64,
                        });
                    }
                    let read_low: [i64; 3] = std::array::from_fn(|axis| grid_low[axis].max(0));
                    let read_high: [i64; 3] =
                        std::array::from_fn(|axis| grid_high[axis].min(i64::from(limits[axis])));
                    if (0..3).any(|axis| read_high[axis] <= read_low[axis]) {
                        continue;
                    }
                    let read_ranges: [Range<u32>; 3] =
                        std::array::from_fn(|axis| read_low[axis] as u32..read_high[axis] as u32);
                    let width = (read_high[0] - read_low[0]) as usize;
                    let height = (read_high[1] - read_low[1]) as usize;
                    let depth = (read_high[2] - read_low[2]) as usize;
                    let count = width * height * depth;
                    let rendered = raster.render_visible(
                        None,
                        read_ranges[0].clone(),
                        read_ranges[1].clone(),
                        read_ranges[2].clone(),
                    );
                    let mut present = vec![false; total];
                    let mut occupied = vec![false; total];
                    for z in 0..depth {
                        let gz = (read_low[2] + z as i64 - grid_low[2]) as usize;
                        for y in 0..height {
                            let gy = (read_low[1] + y as i64 - grid_low[1]) as usize;
                            for x in 0..width {
                                let label = rendered[x + width * (y + height * z)];
                                if label == 0 {
                                    continue;
                                }
                                let gx = (read_low[0] + x as i64 - grid_low[0]) as usize;
                                let index = gx + dims[0] * (gy + dims[1] * gz);
                                occupied[index] = true;
                                if label as usize == object + 1 {
                                    present[index] = true;
                                }
                            }
                        }
                    }
                    if !present.iter().any(|held| *held) {
                        continue;
                    }
                    let mut labels = vec![0i16; total];
                    let inner_limit = (0..3)
                        .filter(|axis| active[*axis])
                        .map(|axis| (dims[axis] as f32 * spacing[axis]).powi(2))
                        .sum::<f32>()
                        .sqrt()
                        .max(1.0e-3);
                    let mut complement = vec![false; total];
                    for (slot, held) in complement.iter_mut().zip(&present) {
                        *slot = !*held;
                    }
                    let inner = distance_field(&complement, dims, spacing, inner_limit);
                    for (index, held) in present.iter().enumerate() {
                        if !*held {
                            continue;
                        }
                        let distance = (inner[index] - half).max(0.0);
                        let bin =
                            ((distance / bin_width).floor() as usize).min(DISTANCE_BIN_LIMIT - 1);
                        labels[index] = (bin + 1) as i16;
                    }
                    drop(inner);
                    drop(complement);
                    let outer_limit = OUTER_BINS as f32 * bin_width
                        + half
                        + (0..3)
                            .filter(|axis| active[*axis])
                            .map(|axis| spacing[axis])
                            .fold(0.0, f32::max);
                    let outer = distance_field(&present, dims, spacing, outer_limit);
                    for z in 0..dims[2] {
                        let abs_z = grid_low[2] + z as i64;
                        if abs_z < 0 || abs_z >= i64::from(limits[2]) {
                            continue;
                        }
                        for y in 0..dims[1] {
                            let abs_y = grid_low[1] + y as i64;
                            if abs_y < 0 || abs_y >= i64::from(limits[1]) {
                                continue;
                            }
                            for x in 0..dims[0] {
                                let abs_x = grid_low[0] + x as i64;
                                if abs_x < 0 || abs_x >= i64::from(limits[0]) {
                                    continue;
                                }
                                let index = x + dims[0] * (y + dims[1] * z);
                                if occupied[index] {
                                    continue;
                                }
                                let distance = (outer[index] - half).max(0.0);
                                let bin = (distance / bin_width).floor() as usize;
                                if bin < OUTER_BINS {
                                    labels[index] = -((bin + 1) as i16);
                                }
                            }
                        }
                    }
                    drop(outer);
                    drop(present);
                    drop(occupied);
                    for channel in 0..bins {
                        let no_data = pyramid
                            .channels()
                            .get(channel)
                            .and_then(ChannelInfo::no_data);
                        let data = reader
                            .read_region(time, level, channel, &read_ranges, &warps, cancel)
                            .map_err(Fault::from)?;
                        let mut values = vec![0.0f32; count];
                        data.write_values_absent_as_nan(no_data, &mut values);
                        for z in 0..dims[2] {
                            let abs_z = grid_low[2] + z as i64;
                            if abs_z < read_low[2] || abs_z >= read_high[2] {
                                continue;
                            }
                            let rz = (abs_z - read_low[2]) as usize;
                            for y in 0..dims[1] {
                                let abs_y = grid_low[1] + y as i64;
                                if abs_y < read_low[1] || abs_y >= read_high[1] {
                                    continue;
                                }
                                let ry = (abs_y - read_low[1]) as usize;
                                for x in 0..dims[0] {
                                    let abs_x = grid_low[0] + x as i64;
                                    if abs_x < read_low[0] || abs_x >= read_high[0] {
                                        continue;
                                    }
                                    let label = labels[x + dims[0] * (y + dims[1] * z)];
                                    if label == 0 {
                                        continue;
                                    }
                                    let rx = (abs_x - read_low[0]) as usize;
                                    let value = values[rx + width * (ry + height * rz)];
                                    if !value.is_finite() {
                                        continue;
                                    }
                                    let value = f64::from(value);
                                    if label > 0 {
                                        inside.push((label - 1) as usize, channel, value);
                                    } else {
                                        outside.push((-label - 1) as usize, channel, value);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        progress(time, time as usize + 1, frames.max(1) as usize);
    }
    let inside = inside.finish();
    let outside = outside.finish();
    if inside
        .iter()
        .flat_map(DistanceBin::stats)
        .all(|stat| stat.is_empty())
    {
        return Err(Fault::DistanceProfileEmpty);
    }
    Ok(DistanceProfile::new(bin_width, names, inside, outside))
}

pub fn csv_text(profile: &DistanceProfile) -> String {
    let mut text = grana_measure::csv::line(&[
        "side",
        "distance_start",
        "distance_end",
        "channel",
        "mean",
        "std",
        "voxels",
    ]);
    for side in [DistanceSide::Inside, DistanceSide::Outside] {
        for (bin, values) in profile.bins(side).iter().enumerate() {
            let (start, end) = profile
                .range(side, bin)
                .expect("every bin of a profile has a distance range");
            for (channel, stat) in values.stats().iter().enumerate() {
                let voxels = stat.voxels().to_string();
                let mean = format!("{:.6}", stat.mean());
                let deviation = format!("{:.6}", stat.deviation());
                let start = format!("{start:.4}");
                let end = format!("{end:.4}");
                text.push_str(&grana_measure::csv::line(&[
                    side.key(),
                    &start,
                    &end,
                    &profile.names()[channel],
                    &mean,
                    &deviation,
                    &voxels,
                ]));
            }
        }
    }
    text
}
