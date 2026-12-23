use grana_base::sync::Cancel;
use std::path::PathBuf;

use crate::channels::Channels;
use grana_analysis::{LabelBuilder, LabelSlab, trace_halo};
use grana_core::{Pyramid, VoxelData};
use grana_object::ObjectIdSource;
use grana_scene::{Drifts, ObjectFrame};

use crate::event::Event;
use grana_base::fault::Fault;

const TILE_X: u32 = 128;
const TILE_Y: u32 = 128;
const TILE_Z: u32 = 32;

pub struct ImportRequest {
    pub(super) channel: usize,
    pub(super) label: String,
    pub(super) drifts: Drifts,
    pub(super) ids: ObjectIdSource,
}

impl ImportRequest {
    pub fn new(channel: usize, label: &str, drifts: Drifts, ids: ObjectIdSource) -> Self {
        assert!(!label.trim().is_empty(), "an import names a label image");
        Self {
            channel,
            label: label.to_string(),
            drifts,
            ids,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

pub fn import(
    reader: &Channels,
    request: ImportRequest,
    cancel: &Cancel,
    sink: &mut dyn FnMut(Event),
) -> Result<(), Fault> {
    let labels = reader
        .labels()
        .map_err(|error| Fault::external(String::from(error)))?;
    let Some(label) = labels.get(&request.label) else {
        let candidate = PathBuf::from(&request.label);
        if candidate.exists() {
            return super::label_file::import(reader, &candidate, &request, cancel, sink);
        }
        return Err(Fault::NoLabelImage {
            name: request.label.clone(),
        });
    };
    let pyramid = reader.pyramid();
    let (label_level, image_level) = match_levels(pyramid, label)?;
    let info = pyramid.level(image_level);
    let extent = info.extent();
    let limits = [extent.x(), extent.y(), extent.z()];
    let frames = pyramid.frame_count();
    let mut cores = Vec::new();
    for z in (0..limits[2]).step_by(TILE_Z as usize) {
        for y in (0..limits[1]).step_by(TILE_Y as usize) {
            for x in (0..limits[0]).step_by(TILE_X as usize) {
                cores.push((
                    [x, y, z],
                    [
                        TILE_X.min(limits[0] - x),
                        TILE_Y.min(limits[1] - y),
                        TILE_Z.min(limits[2] - z),
                    ],
                ));
            }
        }
    }
    let total = cores.len() * frames as usize;
    let mut done = 0usize;
    sink(Event::Progress {
        time: 0,
        done,
        total,
    });
    for time in 0..frames {
        let warp = request.drifts.warp(request.channel, time);
        let voxels = info
            .basis()
            .untransform(warp.translation())
            .map(|value| value.round() as i64);
        let mut builder = LabelBuilder::new(image_level, info, &reader.no_data());
        let volume_size = u64::from(limits[0]) * u64::from(limits[1]) * u64::from(limits[2]);
        let mut full_labels =
            vec![0u32; usize::try_from(volume_size).map_err(|_| Fault::Cancelled)?];
        let halo = trace_halo();
        for (origin, core) in &cores {
            if cancel.cancelled() {
                return Ok(());
            }
            let mut window = [[0u32; 2]; 3];
            for axis in 0..3 {
                window[axis] = [
                    origin[axis].saturating_sub(halo),
                    origin[axis]
                        .saturating_add(core[axis])
                        .saturating_add(halo)
                        .min(limits[axis]),
                ];
            }
            let mut span = [0u32; 3];
            let mut shift = [0u32; 3];
            for axis in 0..3 {
                span[axis] = window[axis][1] - window[axis][0];
                shift[axis] = origin[axis] - window[axis][0];
            }
            let ranges = [
                window[0][0]..window[0][1],
                window[1][0]..window[1][1],
                window[2][0]..window[2][1],
            ];
            let data = match warp.field_grid() {
                None if warp.affine_parts().is_none() => label
                    .read(time, label_level, &ranges, voxels)
                    .map_err(|error| Fault::external(error.to_string()))?,
                _ => warped(label, time, label_level, &ranges, info, warp, limits)?,
            };
            let warps = request.drifts.warps(time, pyramid.channel_count());
            let mut channels = Vec::with_capacity(pyramid.channel_count());
            for channel in 0..pyramid.channel_count() {
                let values: VoxelData = reader
                    .read_region(time, image_level, channel, &ranges, &warps, cancel)
                    .map_err(|error| Fault::external(error.to_string()))?;
                channels.push(values);
            }
            let truncated = grana_analysis::truncated_objects(
                &data,
                [window[0][0], window[1][0], window[2][0]],
                shift,
                *core,
                span,
                |cell| (0..3).any(|axis| cell[axis] >= limits[axis]),
            );
            let full_width = limits[0] as usize;
            let full_height = limits[1] as usize;
            let span_width = span[0] as usize;
            let span_height = span[1] as usize;
            for z in 0..core[2] as usize {
                let source_z = (z + shift[2] as usize) * span_height;
                let target_z = (origin[2] as usize + z) * full_height;
                for y in 0..core[1] as usize {
                    let source_row =
                        (source_z + y + shift[1] as usize) * span_width + shift[0] as usize;
                    let target_row =
                        (target_z + y + origin[1] as usize) * full_width + origin[0] as usize;
                    full_labels[target_row..target_row + core[0] as usize]
                        .copy_from_slice(&data[source_row..source_row + core[0] as usize]);
                }
            }
            builder.push(LabelSlab {
                origin: [window[0][0], window[1][0], window[2][0]],
                shift,
                core: *core,
                extent: span,
                labels: &data,
                channels: &channels,
                truncated: &truncated,
            });
            done += 1;
            sink(Event::Progress { time, done, total });
        }
        if let Some(set) = builder.finish() {
            let maximum = full_labels.iter().copied().max().unwrap_or(0) as usize;
            let mut slot_of = vec![0u32; maximum + 1];
            for (slot, source) in set.sources().iter().enumerate() {
                slot_of[*source as usize] = (slot + 1) as u32;
            }
            let map = grana_object::VoxelLabels::from_labels(
                set.level(),
                [0, 0, 0],
                limits,
                &full_labels,
                set.object_count() as u32,
                &slot_of,
            );
            let set = set.with_label_map(std::sync::Arc::new(map));
            sink(Event::Frame {
                time,
                frame: ObjectFrame::Surfaces(set).committed(&request.ids),
            });
        }
    }
    if cancel.cancelled() {
        return Ok(());
    }
    sink(Event::Done);
    Ok(())
}

fn warped(
    label: &grana_image::Label,
    time: u32,
    level: usize,
    ranges: &[std::ops::Range<u32>; 3],
    info: grana_core::Level,
    warp: &grana_warp::Warp,
    limits: [u32; 3],
) -> Result<Vec<u32>, Fault> {
    use glam::Vec3;
    let inverse = info.basis().inverse();
    let world_origin = Vec3::from(info.origin());
    let world_matrix = info.basis().matrix();
    let mut low = [f32::INFINITY; 3];
    let mut high = [f32::NEG_INFINITY; 3];
    for corner in 0..8usize {
        let index = [0, 1, 2].map(|axis| {
            if (corner >> axis) & 1 == 1 {
                ranges[axis].end as f32
            } else {
                ranges[axis].start as f32
            }
        });
        let point = (world_origin + world_matrix * Vec3::from(index)).to_array();
        for axis in 0..3 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    let magnitude = warp.bound(low, high);
    let pad = [0, 1, 2].map(|axis| {
        let row = inverse.row(axis);
        (magnitude * (row.x.abs() + row.y.abs() + row.z.abs())).ceil() as i64 + 1
    });
    let source = [0, 1, 2].map(|axis| {
        let start = (i64::from(ranges[axis].start) - pad[axis]).clamp(0, i64::from(limits[axis]));
        let end = (i64::from(ranges[axis].end) + pad[axis]).clamp(0, i64::from(limits[axis]));
        start as u32..(end.max(start) as u32)
    });
    if source.iter().any(|range| range.start >= range.end) {
        return Ok(vec![
            0;
            ranges
                .iter()
                .map(|range| (range.end - range.start) as usize)
                .product()
        ]);
    }
    let raw = label
        .read(time, level, &source, [0; 3])
        .map_err(|error| Fault::external(error.to_string()))?;
    let dims = [0, 1, 2].map(|axis| (source[axis].end - source[axis].start) as usize);
    let origin = Vec3::from(info.origin());
    let matrix = info.basis().matrix();
    let width = (ranges[0].end - ranges[0].start) as usize;
    let height = (ranges[1].end - ranges[1].start) as usize;
    let depth = (ranges[2].end - ranges[2].start) as usize;
    let mut values = vec![0u32; width * height * depth];
    for z in 0..depth {
        for y in 0..height {
            for x in 0..width {
                let index = Vec3::new(
                    ranges[0].start as f32 + x as f32,
                    ranges[1].start as f32 + y as f32,
                    ranges[2].start as f32 + z as f32,
                );
                let centre = origin + matrix * (index + Vec3::splat(0.5));
                let offset = inverse * Vec3::from(warp.sample(centre.to_array()));
                let point = index + offset;
                let nearest = [
                    point.x.round() as i64,
                    point.y.round() as i64,
                    point.z.round() as i64,
                ];
                if (0..3).any(|axis| nearest[axis] < 0 || nearest[axis] >= i64::from(limits[axis]))
                {
                    continue;
                }
                let local = [
                    nearest[0] as usize - source[0].start as usize,
                    nearest[1] as usize - source[1].start as usize,
                    nearest[2] as usize - source[2].start as usize,
                ];
                if (0..3).any(|axis| local[axis] >= dims[axis]) {
                    continue;
                }
                values[x + width * (y + height * z)] =
                    raw[local[0] + dims[0] * (local[1] + dims[1] * local[2])];
            }
        }
    }
    Ok(values)
}

const SLIP: f32 = 1.0e-3;

fn match_levels(pyramid: &Pyramid, label: &grana_image::Label) -> Result<(usize, usize), Fault> {
    let matched = (0..label.level_count())
        .filter_map(|label_level| {
            let info = label.level(label_level)?;
            let image_level = pyramid.levels().iter().position(|level| {
                level.extent() == info.extent() && level.basis().close(info.basis())
            })?;
            Some((label_level, image_level))
        })
        .collect::<Vec<_>>();
    let Some((label_level, image_level)) = matched.first().copied() else {
        return Err(Fault::LabelGrid {
            name: label.name().to_string(),
            held: grids((0..label.level_count()).filter_map(|index| label.level(index))),
            dataset: grids(pyramid.levels().iter().copied()),
        });
    };
    let info = label
        .level(label_level)
        .expect("a matched label level holds its geometry");
    let level = pyramid.level(image_level);
    let spacing = [
        level.spacing().x(),
        level.spacing().y(),
        level.spacing().z(),
    ];
    let slip = (0..3).fold(0.0f32, |slip, axis| {
        slip.max((level.origin()[axis] - info.origin()[axis]).abs() / spacing[axis])
    });
    if slip > SLIP {
        return Err(Fault::LabelSlip {
            name: label.name().to_string(),
            slip,
        });
    }
    Ok((label_level, image_level))
}

fn grids(levels: impl Iterator<Item = grana_core::Level>) -> String {
    let held = levels
        .map(|level| {
            let extent = level.extent();
            let spacing = level.spacing();
            format!(
                "{}×{}×{} at {}/{}/{}",
                extent.x(),
                extent.y(),
                extent.z(),
                spacing.x(),
                spacing.y(),
                spacing.z()
            )
        })
        .collect::<Vec<_>>();
    held.join(", ")
}
