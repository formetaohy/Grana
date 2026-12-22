use std::ops::Range;
use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_core::{Level, Reach};
use grana_measure::{Aggregate, FrameSource, Group, Table};
use grana_object::{IntensityTable, SampleAccumulator};
use grana_scene::{PointSampler, PointsSource, Scene};

use crate::channels::Channels;
use grana_base::fault::Fault;

pub struct Sampler {
    channels: Arc<Channels>,
    cancel: Cancel,
}

impl Sampler {
    pub fn new(channels: Arc<Channels>, cancel: Cancel) -> Self {
        Self { channels, cancel }
    }

    fn ranges(level: Level, point: [f32; 3], reach: Reach) -> Option<[Range<u32>; 3]> {
        let extent = level.extent();
        if extent.voxel_count() == 0 {
            return None;
        }
        let (low, high) = level.bounds();
        if (0..3).any(|axis| point[axis] < low[axis] || point[axis] > high[axis]) {
            return None;
        }
        let mut near = [f32::INFINITY; 3];
        let mut far = [f32::NEG_INFINITY; 3];
        let span = reach.axes();
        for corner in 0..8 {
            let probe = [0, 1, 2].map(|axis| match corner & (1 << axis) {
                0 => point[axis] - span[axis],
                _ => point[axis] + span[axis],
            });
            let voxel = level.voxel_of(probe);
            for axis in 0..3 {
                near[axis] = near[axis].min(voxel[axis]);
                far[axis] = far[axis].max(voxel[axis]);
            }
        }
        let limits = [extent.x(), extent.y(), extent.z()];
        Some([0, 1, 2].map(|axis| {
            let limit = limits[axis].saturating_sub(1) as f32;
            let start = (near[axis] - 0.5).floor().clamp(0.0, limit) as u32;
            let end = (far[axis] - 0.5).ceil().clamp(0.0, limit) as u32 + 1;
            start..end
        }))
    }

    fn inside(level: Level, ranges: &[Range<u32>; 3], point: [f32; 3], reach: Reach) -> Vec<usize> {
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let mut inside = Vec::new();
        for z in ranges[2].clone() {
            for y in ranges[1].clone() {
                for x in ranges[0].clone() {
                    let center = level.voxel_center([x as f32, y as f32, z as f32]);
                    if !reach.holds([0, 1, 2].map(|axis| center[axis] - point[axis])) {
                        continue;
                    }
                    inside.push(
                        (x - ranges[0].start) as usize
                            + width
                                * ((y - ranges[1].start) as usize
                                    + height * (z - ranges[2].start) as usize),
                    );
                }
            }
        }
        inside
    }
}

impl PointSampler for Sampler {
    fn sample(
        &self,
        time: u32,
        points: &[[f32; 3]],
        reach: Reach,
        warps: &grana_warp::Warps,
    ) -> Result<IntensityTable, Fault> {
        let level = self.channels.pyramid().level(0);
        let channels = self.channels.pyramid().channels().len();
        let no_data = self.channels.no_data();
        let mut values = vec![None; points.len() * channels];
        for (object, point) in points.iter().enumerate() {
            let Some(ranges) = Self::ranges(level, *point, reach) else {
                continue;
            };
            let inside = Self::inside(level, &ranges, *point, reach);
            if inside.is_empty() {
                continue;
            }
            for channel in 0..channels {
                let data =
                    self.channels
                        .read_region(time, 0, channel, &ranges, warps, &self.cancel)?;
                let absent = no_data[channel];
                let mut accumulator = SampleAccumulator::new();
                for at in &inside {
                    if absent.is_some_and(|no| no.holds(&data, *at)) {
                        continue;
                    }
                    let value = data.wide_value(*at);
                    if value.is_finite() {
                        accumulator.push(value);
                    }
                }
                values[object * channels + channel] = accumulator.statistics();
            }
        }
        Ok(IntensityTable::new(channels, values))
    }
}

pub fn table(scene: &Scene, channels: &Arc<Channels>, cancel: &Cancel) -> Result<Table, Fault> {
    let source = Arc::new(PointsSource::new(
        scene,
        Arc::new(Sampler::new(Arc::clone(channels), cancel.clone())),
        scene.point_reach(),
    ));
    build(source, scene.dataset.frame_interval())
}

pub fn build(source: Arc<PointsSource>, frame_interval: f32) -> Result<Table, Fault> {
    let frames: Arc<dyn FrameSource> = source.clone();
    let table = Table::build(
        frames,
        None,
        frame_interval,
        Group::Object,
        Aggregate::MEAN,
        None,
    );
    if let Some(fault) = source.fault() {
        return Err(fault.clone());
    }
    if table.rows() == 0 {
        return Err(Fault::NoMeasurementPoint);
    }
    let columns = (0..table.columns().len()).collect::<Vec<_>>();
    table.retain(columns.iter().copied());
    table.materialize_many(&columns);
    Ok(table)
}
