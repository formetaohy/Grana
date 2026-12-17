use std::collections::{BTreeMap, HashMap};

use glam::Vec3;
use grana_i18n::Fault;
use grana_scene::{PixelClassifierSpec, PixelModel, PixelStrokeClass};
use grana_sync::Cancel;
use grana_volume::Level;

use super::operator::{RegionSource, smooth_field};
use super::{ChannelSource, Channels};

const TILE: u32 = 32;
const SAMPLE_LIMIT: usize = 16_384;
const MINIMUM_SAMPLES: usize = 2;

#[derive(Clone, Copy)]
struct Sample {
    frame: u32,
    cell: [u32; 3],
    label: bool,
}

impl Channels {
    pub fn train_pixel_classifier(
        &self,
        drifts: &grana_scene::Drifts,
        classifier: &PixelClassifierSpec,
        cancel: &Cancel,
    ) -> Result<PixelModel, Fault> {
        let level = self.level(0).map_err(Fault::from)?;
        let frames = self.pyramid.frame_count();
        let extent = level.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        let mut cells: BTreeMap<(u32, [u32; 3]), bool> = BTreeMap::new();
        for stroke in classifier.strokes() {
            if stroke.frame() >= frames {
                return Err(Fault::PixelStrokeFrame {
                    frame: stroke.frame(),
                });
            }
            for point in stroke.points() {
                paint(
                    &mut cells,
                    level,
                    limits,
                    stroke.frame(),
                    stroke.class(),
                    stroke.radius(),
                    *point,
                );
            }
        }
        let mut positives = Vec::new();
        let mut negatives = Vec::new();
        for ((frame, cell), positive) in cells {
            if positive {
                positives.push((frame, cell));
            } else {
                negatives.push((frame, cell));
            }
        }
        let positives = decimate(positives);
        let negatives = decimate(negatives);
        if positives.len() < MINIMUM_SAMPLES || negatives.len() < MINIMUM_SAMPLES {
            return Err(Fault::PixelSamples {
                minimum: MINIMUM_SAMPLES,
                positives: positives.len(),
                negatives: negatives.len(),
            });
        }
        let mut tiles: BTreeMap<(u32, [u32; 3]), Vec<Sample>> = BTreeMap::new();
        for (label, held) in [(true, positives), (false, negatives)] {
            for (frame, cell) in held {
                let tile = cell.map(|value| value / TILE);
                tiles
                    .entry((frame, tile))
                    .or_default()
                    .push(Sample { frame, cell, label });
            }
        }
        let mut warps = HashMap::new();
        let mut samples = Vec::new();
        let mut labels = Vec::new();
        let mut finite_positive = 0usize;
        let mut finite_negative = 0usize;
        for (_, mut tile) in tiles {
            if cancel.cancelled() {
                return Err(Fault::Cancelled);
            }
            tile.sort_unstable_by_key(|sample| (sample.cell, sample.label));
            let (frame, start, ranges) = ranges(&tile);
            let warps = warps
                .entry(frame)
                .or_insert_with(|| drifts.warps(frame, self.reader.pyramid().channel_count()));
            let source = ChannelSource {
                channels: self,
                time: frame,
                level: 0,
                warps,
                cancel,
            };
            let width = (ranges[0].end - ranges[0].start) as usize;
            let height = (ranges[1].end - ranges[1].start) as usize;
            let count = width * height * (ranges[2].end - ranges[2].start) as usize;
            let feature_count = classifier.feature_count();
            let mut rows = vec![vec![f64::NAN; feature_count]; tile.len()];
            for (slot, (channel, sigma)) in classifier.features().enumerate() {
                let info = self
                    .pyramid
                    .channels()
                    .get(channel)
                    .ok_or(Fault::PixelFeatures)?;
                let data = match sigma {
                    None => source.read(channel, &ranges).map_err(Fault::from)?,
                    Some(sigma) => {
                        smooth_field(self.name(), &source, &ranges, level, channel, sigma, info)
                            .map_err(Fault::from)?
                    }
                };
                let mut values = vec![f32::NAN; count];
                data.write_values_absent_as_nan(info.no_data(), &mut values);
                for (row, sample) in rows.iter_mut().zip(&tile) {
                    let local = [0, 1, 2].map(|axis| (sample.cell[axis] - start[axis]) as usize);
                    row[slot] =
                        f64::from(values[local[0] + width * (local[1] + height * local[2])]);
                }
            }
            for (row, sample) in rows.into_iter().zip(tile) {
                if row.iter().all(|value| value.is_finite()) {
                    if sample.label {
                        finite_positive += 1;
                    } else {
                        finite_negative += 1;
                    }
                    samples.push(row);
                    labels.push(sample.label);
                }
            }
        }
        if finite_positive < MINIMUM_SAMPLES || finite_negative < MINIMUM_SAMPLES {
            return Err(Fault::PixelSamples {
                minimum: MINIMUM_SAMPLES,
                positives: finite_positive,
                negatives: finite_negative,
            });
        }
        PixelModel::fit(classifier.feature_count(), &samples, &labels)
    }
}

fn decimate<T: Copy>(values: Vec<T>) -> Vec<T> {
    if values.len() <= SAMPLE_LIMIT {
        return values;
    }
    (0..SAMPLE_LIMIT)
        .map(|index| values[index * values.len() / SAMPLE_LIMIT])
        .collect()
}

fn ranges(tile: &[Sample]) -> (u32, [u32; 3], [std::ops::Range<u32>; 3]) {
    let mut low = [u32::MAX; 3];
    let mut high = [0u32; 3];
    for sample in tile {
        for axis in 0..3 {
            low[axis] = low[axis].min(sample.cell[axis]);
            high[axis] = high[axis].max(sample.cell[axis] + 1);
        }
    }
    let ranges = [0, 1, 2].map(|axis| low[axis]..high[axis]);
    (tile[0].frame, low, ranges)
}

fn paint(
    cells: &mut BTreeMap<(u32, [u32; 3]), bool>,
    level: Level,
    limits: [u32; 3],
    frame: u32,
    class: PixelStrokeClass,
    radius: f32,
    center: [f32; 3],
) {
    let continuous = level.voxel_of(center);
    if continuous.iter().any(|value| !value.is_finite()) {
        return;
    }
    let spacing = level.voxel();
    let mut low = [0i64; 3];
    let mut high = [0i64; 3];
    for axis in 0..3 {
        let reach = radius / spacing[axis];
        let limit = limits[axis] as i64;
        low[axis] = (continuous[axis] - reach).floor().clamp(0.0, limit as f32) as i64;
        high[axis] = (((continuous[axis] + reach).ceil() as i64) + 1).clamp(0, limit);
        if high[axis] <= low[axis] {
            return;
        }
    }
    let sphere = radius * radius;
    for z in low[2]..high[2] {
        for y in low[1]..high[1] {
            for x in low[0]..high[0] {
                let cell = [x as u32, y as u32, z as u32];
                let offset = Vec3::from(level.voxel_center([x as f32, y as f32, z as f32]))
                    - Vec3::from(center);
                if offset.length_squared() > sphere {
                    continue;
                }
                match class {
                    PixelStrokeClass::Foreground => {
                        cells.insert((frame, cell), true);
                    }
                    PixelStrokeClass::Background => {
                        cells.insert((frame, cell), false);
                    }
                    PixelStrokeClass::Erase => {
                        cells.remove(&(frame, cell));
                    }
                }
            }
        }
    }
}
