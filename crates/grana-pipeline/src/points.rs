use std::ops::Range;
use std::sync::Arc;

use grana_measure::{Aggregate, FrameSource, Group, Table};
use grana_object::{IntensityTable, SampleAccumulator};
use grana_scene::{PointSampler, PointsSource, Scene};
use grana_volume::{Level, Reach};

use crate::channels::Channels;

pub struct Sampler {
    channels: Arc<Channels>,
}

impl Sampler {
    pub fn new(channels: Arc<Channels>) -> Self {
        Self { channels }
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
        for corner in 0..8 {
            let probe = [0, 1, 2].map(|axis| match corner & (1 << axis) {
                0 => point[axis] - reach.along(axis),
                _ => point[axis] + reach.along(axis),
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
    ) -> Result<IntensityTable, String> {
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
                let data = self
                    .channels
                    .read_region(time, 0, channel, &ranges, warps)?;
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

pub fn table(scene: &Scene, channels: &Arc<Channels>) -> Result<Table, String> {
    let source = Arc::new(PointsSource::new(
        scene,
        Arc::new(Sampler::new(Arc::clone(channels))),
        scene.point_reach(),
    ));
    build(source, scene.dataset.frame_interval())
}

pub fn build(source: Arc<PointsSource>, frame_interval: f32) -> Result<Table, String> {
    let frames: Arc<dyn FrameSource> = source.clone();
    let table = Table::build(
        frames,
        None,
        frame_interval,
        Group::Object,
        Aggregate::MEAN,
        None,
    )
    .ok_or_else(|| "the scene holds no measurement point to tabulate".to_string())?;
    if let Some(detail) = source.fault() {
        return Err(detail.to_string());
    }
    let columns = (0..table.columns().len()).collect::<Vec<_>>();
    table.retain(columns.iter().copied());
    table.materialize_many(&columns);
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    use grana_image::{Image, Source};
    use grana_scene::Dataset;
    use grana_volume::{Channel, Extent, Spacing, Volume, VolumeSeries, VoxelData};

    fn volume() -> Volume {
        let extent = Extent::new(16, 16, 16);
        let mut values = vec![0.0f32; extent.voxel_count() as usize];
        for z in 0..extent.z() {
            for y in 0..extent.y() {
                for x in 0..extent.x() {
                    values[extent.index(x, y, z) as usize] = (x + 10 * y + 100 * z) as f32;
                }
            }
        }
        values[extent.index(9, 8, 8) as usize] = f32::NAN;
        Volume::new(
            extent,
            Spacing::new(1.0, 1.0, 1.0),
            vec![Channel::new(
                "signal",
                [1.0, 0.0, 0.0],
                VoxelData::F32(values),
            )],
        )
    }

    fn scene() -> (Scene, Arc<Channels>) {
        let image = Arc::new(
            Image::open(&Source::memory(VolumeSeries::new(vec![volume()], 1.0)))
                .expect("the synthetic volume opens"),
        );
        let mut scene = Scene::new(Dataset::synthetic("points", image.pyramid().clone()));
        let channels = Arc::new(Channels::analysis(Arc::clone(&image), &scene));
        let level = image.pyramid().level(0);
        scene
            .annotations
            .add_point(level.voxel_center([8.0, 8.0, 8.0]), None);
        scene
            .annotations
            .add_point(level.voxel_center([0.0, 8.0, 8.0]), None);
        scene
            .annotations
            .add_point(level.voxel_center([30.0, 8.0, 8.0]), None);
        (scene, channels)
    }

    fn value(table: &Table, row: usize, key: &str) -> Option<f32> {
        let column = table
            .columns()
            .iter()
            .position(|column| column.key() == key)
            .unwrap_or_else(|| panic!("the {key} column exists"));
        table.value(row, column).present()
    }

    #[test]
    fn samples_the_reach_of_a_point_without_counting_absent_voxels() {
        let (scene, channels) = scene();
        let table = table(&scene, &channels).expect("the measurement points tabulate");
        assert_eq!(table.rows(), 3, "every point of a frame becomes a row");
        assert_eq!(value(&table, 0, "x_um"), Some(0.5));
        assert_eq!(value(&table, 0, "y_um"), Some(0.5));
        assert_eq!(value(&table, 0, "z_um"), Some(0.5));
        let mean = value(&table, 0, "signal_intensity_mean").expect("the reach holds data");
        assert!(
            (mean - 887.833).abs() < 1.0e-2,
            "a no-data voxel is skipped instead of counted as zero: {mean}"
        );
        assert_eq!(value(&table, 0, "signal_intensity_min"), Some(788.0));
        assert_eq!(value(&table, 0, "signal_intensity_max"), Some(988.0));
        let deviation = value(&table, 0, "signal_intensity_std").expect("the reach holds a spread");
        assert!((deviation - 58.024).abs() < 1.0e-2, "{deviation}");
        let mean = value(&table, 1, "signal_intensity_mean").expect("the reach holds data");
        assert!(
            (mean - 880.167).abs() < 1.0e-2,
            "the voxels outside the dataset are skipped instead of sampled as zero: {mean}"
        );
        assert_eq!(value(&table, 1, "signal_intensity_min"), Some(780.0));
        assert_eq!(
            value(&table, 2, "signal_intensity_mean"),
            None,
            "a point outside the dataset measures no intensity"
        );
    }

    #[test]
    fn samples_the_frame_where_the_drift_displays_it() {
        let extent = Extent::new(24, 16, 16);
        let spacing = Spacing::new(1.0, 1.0, 1.0);
        let spot = |at: [u32; 3]| {
            let mut values = vec![0.0f32; extent.voxel_count() as usize];
            values[extent.index(at[0], at[1], at[2]) as usize] = 1000.0;
            Volume::new(
                extent,
                spacing,
                vec![Channel::new(
                    "signal",
                    [1.0, 0.0, 0.0],
                    VoxelData::F32(values),
                )],
            )
        };
        let image = Arc::new(
            Image::open(&Source::memory(VolumeSeries::new(
                vec![spot([5, 8, 8]), spot([10, 8, 8])],
                1.0,
            )))
            .expect("the drifting sequence opens"),
        );
        let mut scene = Scene::new(Dataset::synthetic("points", image.pyramid().clone()));
        let level = image.pyramid().level(0);
        scene
            .annotations
            .add_point(level.voxel_center([5.0, 8.0, 8.0]), None);
        let steady = scene.sampling_context(0);
        assert!(
            scene.set_drift(grana_scene::Drift::new(
                0,
                0,
                vec![grana_warp::Warp::IDENTITY, grana_warp::Warp::IDENTITY],
            )),
            "the sequence holds its first drift correction"
        );
        assert_eq!(
            scene.sampling_context(0),
            steady,
            "a drift correction that moves nothing leaves the sampling context alone"
        );
        assert!(
            scene.set_drift(grana_scene::Drift::new(
                0,
                0,
                vec![
                    grana_warp::Warp::IDENTITY,
                    grana_warp::Warp::shift([5.0, 0.0, 0.0])
                ],
            )),
            "the sequence holds a drift correction"
        );
        assert_ne!(
            scene.sampling_context(1),
            steady,
            "the aligned frame samples under another context than no drift at all"
        );
        let channels = Arc::new(Channels::analysis(Arc::clone(&image), &scene));
        let table = table(&scene, &channels).expect("the measurement points tabulate");
        assert_eq!(table.rows(), 2, "the point is measured on every frame");
        let still =
            value(&table, 0, "signal_intensity_mean").expect("the reference frame holds data");
        let drifted =
            value(&table, 1, "signal_intensity_mean").expect("the aligned frame holds data");
        assert!(
            (still - 1000.0 / 7.0).abs() < 1.0e-3,
            "the reference frame samples the spot under the point: {still}"
        );
        assert!(
            (drifted - still).abs() < 1.0e-3,
            "the aligned frame samples the spot the drift displays under the point: {drifted}"
        );
    }
}
