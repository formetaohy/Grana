use std::collections::{BTreeMap, HashMap};

use glam::Vec3;
use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_core::Level;
use grana_scene::{PixelClassifierSpec, PixelModel, PixelStrokeClass};

use super::operator::{RegionSource, smooth_field};
use super::{ChannelSource, Channels};

const TILE: u32 = 32;
const SAMPLE_LIMIT: usize = 16_384;
const MINIMUM_SAMPLES: usize = 2;
const CORRECTION_WEIGHT: f64 = 6.0;

#[derive(Clone, Copy)]
struct Cell {
    label: u32,
    correction: bool,
}

#[derive(Clone, Copy)]
struct Sample {
    frame: u32,
    cell: [u32; 3],
    label: usize,
    correction: bool,
}

impl Channels {
    pub fn train_pixel_classifier(
        &self,
        drifts: &grana_scene::Drifts,
        classifier: &PixelClassifierSpec,
        cancel: &Cancel,
        fresh: bool,
    ) -> Result<PixelModel, Fault> {
        let level = self.level(0).map_err(Fault::from)?;
        let frames = self.pyramid.frame_count();
        let extent = level.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        let classes = classifier.classes().len();
        let mut cells: BTreeMap<(u32, [u32; 3]), Cell> = BTreeMap::new();
        for stroke in classifier.strokes() {
            if stroke.frame() >= frames {
                return Err(Fault::PixelStrokeFrame {
                    frame: stroke.frame(),
                });
            }
            for point in stroke.points() {
                paint(&mut cells, level, limits, stroke, *point);
            }
        }
        let mut per_class = vec![Vec::new(); classes];
        for ((frame, cell), annotation) in cells {
            if let Some(held) = per_class.get_mut(annotation.label as usize) {
                held.push(Sample {
                    frame,
                    cell,
                    label: annotation.label as usize,
                    correction: annotation.correction,
                });
            }
        }
        let limit = (SAMPLE_LIMIT / classes).max(MINIMUM_SAMPLES);
        let per_class = per_class
            .into_iter()
            .map(|held| decimate(held, limit))
            .collect::<Vec<_>>();
        let rows = per_class.iter().map(Vec::len).sum::<usize>();
        if per_class.iter().any(|held| held.len() < MINIMUM_SAMPLES) {
            return Err(Fault::PixelSamples {
                minimum: MINIMUM_SAMPLES,
                classes,
                rows,
            });
        }
        let mut tiles: BTreeMap<(u32, [u32; 3]), Vec<Sample>> = BTreeMap::new();
        for held in per_class {
            for sample in held {
                let tile = sample.cell.map(|value| value / TILE);
                tiles.entry((sample.frame, tile)).or_default().push(sample);
            }
        }
        let mut warps = HashMap::new();
        let mut samples = Vec::new();
        let mut labels = Vec::new();
        let mut weights = Vec::new();
        let mut finite = vec![0usize; classes];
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
                    finite[sample.label] += 1;
                    samples.push(row);
                    labels.push(sample.label);
                    weights.push(if sample.correction {
                        CORRECTION_WEIGHT
                    } else {
                        1.0
                    });
                }
            }
        }
        if finite.iter().any(|count| *count < MINIMUM_SAMPLES) {
            return Err(Fault::PixelSamples {
                minimum: MINIMUM_SAMPLES,
                classes,
                rows: samples.len(),
            });
        }
        PixelModel::fit_incremental(
            classifier.feature_count(),
            classes,
            &samples,
            &labels,
            &weights,
            if fresh { None } else { classifier.model() },
        )
    }
}

fn decimate(values: Vec<Sample>, limit: usize) -> Vec<Sample> {
    if values.len() <= limit {
        return values;
    }
    let corrections = values
        .iter()
        .copied()
        .filter(|sample| sample.correction)
        .collect::<Vec<_>>();
    let annotations = values
        .into_iter()
        .filter(|sample| !sample.correction)
        .collect::<Vec<_>>();
    if corrections.is_empty() {
        return sample_evenly(annotations, limit);
    }
    if corrections.len() >= limit {
        return sample_evenly(corrections, limit);
    }
    let room = limit - corrections.len();
    let mut kept = corrections;
    kept.extend(sample_evenly(annotations, room));
    kept
}

fn sample_evenly<T: Copy>(values: Vec<T>, limit: usize) -> Vec<T> {
    if values.len() <= limit {
        return values;
    }
    (0..limit)
        .map(|index| values[index * values.len() / limit])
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
    cells: &mut BTreeMap<(u32, [u32; 3]), Cell>,
    level: Level,
    limits: [u32; 3],
    stroke: &grana_scene::PixelStroke,
    center: [f32; 3],
) {
    let frame = stroke.frame();
    let class = stroke.class();
    let correction = stroke.is_correction();
    let radius = stroke.radius();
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
                    PixelStrokeClass::Class(code) => {
                        cells.insert(
                            (frame, cell),
                            Cell {
                                label: code,
                                correction,
                            },
                        );
                    }
                    PixelStrokeClass::Erase => {
                        cells.remove(&(frame, cell));
                    }
                }
            }
        }
    }
}
