use super::*;

use glam::Vec3;

const PICK_SIDE: u32 = 128;
const PICK_FLOOR: f32 = 0.1;
const PICK_STRIDE: f32 = 0.25;

impl Session {
    pub fn seed_peak(
        &self,
        channel: usize,
        origin: Vec3,
        direction: Vec3,
    ) -> Result<Option<[f32; 3]>, Fault> {
        let Some(scene) = self.document.scene.as_ref() else {
            return Ok(None);
        };
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            return Ok(None);
        };
        if channel >= channels.image().pyramid().channel_count() {
            return Ok(None);
        }
        let pyramid = channels.pyramid();
        let level = pick_level(pyramid);
        let info = pyramid.level(level);
        let extent = info.extent();
        let Some((entry, exit)) = info.interval(origin.to_array(), direction.to_array()) else {
            return Ok(None);
        };
        let start = origin + direction * entry.max(0.0);
        let end = origin + direction * exit;
        let first = info.voxel_of(start.to_array());
        let last = info.voxel_of(end.to_array());
        let limits = [extent.x(), extent.y(), extent.z()];
        let mut ranges = [0..0, 0..0, 0..0];
        for axis in 0..3 {
            let low = first[axis].min(last[axis]).floor() - 1.0;
            let high = last[axis].max(first[axis]).ceil() + 1.0;
            let start = low.clamp(0.0, limits[axis] as f32 - 1.0).floor() as u32;
            let mut end = high.clamp(1.0, limits[axis] as f32).ceil() as u32;
            if end <= start {
                end = start + 1;
            }
            ranges[axis] = start..end;
        }
        let source_channel = &pyramid.channels()[channel];
        let floor = source_channel.intensity().value(PICK_FLOOR);
        let time = scene.time();
        let data = channels
            .read_region(
                time,
                level,
                channel,
                &ranges,
                &scene.drift_warps(time),
                &grana_sync::Cancel::new(),
            )
            .map_err(Fault::from)?;
        let mut values = vec![0.0f32; data.voxel_count()];
        data.write_values_absent_as_nan(source_channel.no_data(), &mut values);
        let voxel = info.voxel();
        let step = (PICK_STRIDE
            * voxel
                .iter()
                .fold(f32::INFINITY, |low, value| low.min(*value)))
        .max(1.0e-6);
        let width = (ranges[0].end - ranges[0].start) as usize;
        let height = (ranges[1].end - ranges[1].start) as usize;
        let cell_limits = [extent.x() as i64, extent.y() as i64, extent.z() as i64];
        let mut best: Option<(f32, [u32; 3])> = None;
        let mut t = entry.max(0.0);
        while t <= exit {
            let point = origin + direction * t;
            let at = info.voxel_of(point.to_array());
            let cell = [0, 1, 2]
                .map(|axis| (at[axis].floor() as i64).clamp(0, cell_limits[axis] - 1) as u32);
            let relative = [
                (cell[0] - ranges[0].start) as usize,
                (cell[1] - ranges[1].start) as usize,
                (cell[2] - ranges[2].start) as usize,
            ];
            let index = relative[0] + width * (relative[1] + height * relative[2]);
            let raw = values[index];
            if raw.is_finite() && best.is_none_or(|(value, _)| raw > value) {
                best = Some((raw, cell));
            }
            t += step;
        }
        let Some((raw, cell)) = best else {
            return Ok(None);
        };
        if raw < floor {
            return Ok(None);
        }
        Ok(Some(info.voxel_center(cell.map(|value| value as f32))))
    }
}

fn pick_level(pyramid: &grana_volume::Pyramid) -> usize {
    let mut level = 0;
    for index in 0..pyramid.level_count() {
        if pyramid.level(index).extent().max_dimension() >= PICK_SIDE {
            level = index;
        }
    }
    level
}
