use std::sync::Arc;

use grana_analysis::{LabelBuilder, LabelSlab, trace_halo};
use grana_base::sync::Cancel;
use grana_core::{Level, Spacing, VoxelData};
use grana_object::{
    Mask, MaskEdit, MaskMode, MaskTool, ObjectAnchor, Roi, Shape, SurfaceSet, assign,
};
use grana_scene::{Drifts, ObjectFrame, ObjectSource};

use crate::channels::Channels;
use grana_base::fault::Fault;

const SLAB: u32 = 32;
const WAND_MARGIN: u32 = 16;
const WAND_GROWTH: u32 = 4;
const BLOCK_LIMIT: u64 = 512 << 20;

pub struct MaskRequest<'a> {
    pub channel: usize,
    pub strokes: &'a [MaskEdit],
    pub drifts: &'a Drifts,
}

pub fn mask(
    reader: &Channels,
    source: &ObjectSource,
    voxel: Spacing,
    request: &MaskRequest<'_>,
    cancel: &Cancel,
) -> Result<Vec<crate::run::EditedFrame>, Fault> {
    let mut edited = Vec::new();
    for (frame, strokes) in grouped(request.strokes) {
        if frame >= source.frames() {
            return Err(Fault::EditFrame { frame });
        }
        let Some(current) = source.frame(frame)? else {
            return Err(Fault::EditNoObjects { frame });
        };
        let bodies = match current.as_ref() {
            ObjectFrame::Surfaces(set) => set,
            ObjectFrame::Cells(cells) => cells.bodies(),
            ObjectFrame::Spots(_) | ObjectFrame::Filaments(_) | ObjectFrame::Spines(_) => {
                return Err(Fault::MaskSurfaceOnly);
            }
        };
        let level = bodies.level();
        let targets = targets(bodies, &strokes, voxel, frame)?;
        let mut edits = Vec::with_capacity(targets.len());
        for (object, strokes) in targets {
            edits.push((
                object,
                edit_object(
                    reader, bodies, object, &strokes, frame, request, level, cancel,
                )?,
            ));
        }
        let patches = edits
            .iter()
            .map(|(object, replacement)| (*object, replacement.as_ref()))
            .collect::<Vec<_>>();
        let next = match current.as_ref() {
            ObjectFrame::Surfaces(set) => set
                .edited(&patches)
                .map(|next| {
                    next.filter(|set| !set.is_empty())
                        .map(ObjectFrame::Surfaces)
                })
                .map_err(|error| Fault::external(error.to_string()))?,
            ObjectFrame::Cells(cells) => cells
                .edited(&patches)
                .map(|next| next.filter(|set| !set.is_empty()).map(ObjectFrame::Cells))
                .map_err(|error| Fault::external(error.to_string()))?,
            ObjectFrame::Spots(_) | ObjectFrame::Filaments(_) | ObjectFrame::Spines(_) => {
                return Err(Fault::MaskSurfaceOnly);
            }
        };
        edited.push((frame, next.map(Arc::new)));
    }
    Ok(edited)
}

fn grouped(strokes: &[MaskEdit]) -> Vec<(u32, Vec<&MaskEdit>)> {
    let mut frames: Vec<(u32, Vec<&MaskEdit>)> = Vec::new();
    for stroke in strokes {
        match frames
            .iter_mut()
            .find(|(frame, _)| *frame == stroke.frame())
        {
            Some((_, edits)) => edits.push(stroke),
            None => frames.push((stroke.frame(), vec![stroke])),
        }
    }
    frames.sort_unstable_by_key(|(frame, _)| *frame);
    frames
}

fn targets<'a>(
    current: &SurfaceSet,
    strokes: &[&'a MaskEdit],
    voxel: Spacing,
    frame: u32,
) -> Result<Vec<(usize, Vec<&'a MaskEdit>)>, Fault> {
    let anchors = current
        .objects()
        .iter()
        .map(|statistics| ObjectAnchor::new(statistics.centroid(), statistics.bounds()))
        .collect::<Vec<_>>();
    let recorded = strokes
        .iter()
        .map(|stroke| stroke.anchor())
        .collect::<Vec<_>>();
    let resolved = assign(&recorded, &anchors, voxel);
    let mut targets: Vec<(usize, Vec<&MaskEdit>)> = Vec::new();
    for (index, target) in resolved.into_iter().enumerate() {
        let Some(target) = target else {
            return Err(Fault::StrokeNoSurface {
                frame,
                stroke: index,
            });
        };
        match targets.iter_mut().find(|(object, _)| *object == target) {
            Some((_, edits)) => edits.push(strokes[index]),
            None => targets.push((target, vec![strokes[index]])),
        }
    }
    Ok(targets)
}

#[allow(clippy::too_many_arguments)]
fn edit_object(
    reader: &Channels,
    current: &SurfaceSet,
    object: usize,
    strokes: &[&MaskEdit],
    frame: u32,
    request: &MaskRequest<'_>,
    level: usize,
    cancel: &Cancel,
) -> Result<Option<SurfaceSet>, Fault> {
    let inspected = level_of(reader, level)?;
    let roi = Roi::new(vec![Some(single_shape(current, object)?)]);
    let base = roi.mask(inspected, 0)?;
    if base.is_empty() {
        return Ok(None);
    }
    let window = block(inspected, &base, strokes);
    let mut regions = Vec::with_capacity(strokes.len());
    for stroke in strokes {
        regions.push(match stroke.tool() {
            MaskTool::Wand => Some(flood(
                reader, request, stroke, &window, frame, level, cancel,
            )?),
            MaskTool::Brush => None,
        });
    }
    let cover = cover(inspected, &base, &regions);
    let mut mask = base.extended(cover.origin, cover.extent);
    for (stroke, region) in strokes.iter().zip(&regions) {
        match (stroke.tool(), stroke.mode(), region) {
            (MaskTool::Brush, MaskMode::Add, _) => {
                for point in stroke.points() {
                    mask.filled(*point, stroke.radius());
                }
            }
            (MaskTool::Brush, MaskMode::Remove, _) => {
                for point in stroke.points() {
                    mask.cleared(*point, stroke.radius());
                }
            }
            (MaskTool::Wand, MaskMode::Add, Some(region)) => mask.united(region),
            (MaskTool::Wand, MaskMode::Remove, Some(region)) => mask.subtracting(region),
            (MaskTool::Wand, _, None) => unreachable!("a wand stroke floods a region"),
        }
    }
    if mask.count() == 0 {
        return Ok(None);
    }
    rebuild(reader, level, &mask, frame, request, cancel).map(Some)
}

fn single_shape(set: &SurfaceSet, object: usize) -> Result<Shape, Fault> {
    let packed = set
        .geometry()
        .map_err(|error| Fault::external(error.to_string()))?;
    let keep = (0..packed.object_count())
        .map(|index| index == object)
        .collect::<Vec<_>>();
    Ok(Shape::mesh(Arc::new(packed.retain(&keep))))
}

fn level_of(reader: &Channels, level: usize) -> Result<Level, Fault> {
    reader
        .pyramid()
        .levels()
        .get(level)
        .copied()
        .ok_or(Fault::LevelMissing { level })
}

struct Block {
    origin: [u32; 3],
    extent: [u32; 3],
}

fn block(level: Level, base: &Mask, strokes: &[&MaskEdit]) -> Block {
    let limits = level.extent();
    let limits = [limits.x(), limits.y(), limits.z()];
    let voxel = level.voxel();
    let brush = strokes
        .iter()
        .filter(|stroke| stroke.tool() == MaskTool::Brush)
        .map(|stroke| stroke.radius())
        .fold(0.0, f32::max);
    let origin = base.origin();
    let extent = base.extent();
    let mut low = [0u32; 3];
    let mut high = [0u32; 3];
    for axis in 0..3 {
        let reach = if brush > 0.0 {
            (brush / voxel[axis]).ceil() as u32 + 2
        } else {
            WAND_MARGIN
        };
        low[axis] = origin[axis].saturating_sub(reach);
        high[axis] = origin[axis]
            .saturating_add(extent[axis])
            .saturating_add(reach)
            .min(limits[axis]);
    }
    Block {
        origin: low,
        extent: [0, 1, 2].map(|axis| high[axis] - low[axis]),
    }
}

fn cover(level: Level, base: &Mask, regions: &[Option<Mask>]) -> Block {
    let limits = level.extent();
    let limits = [limits.x(), limits.y(), limits.z()];
    let mut low = base.origin();
    let mut high = [0, 1, 2].map(|axis| base.origin()[axis] + base.extent()[axis]);
    for region in regions.iter().flatten() {
        for cell in region.cells() {
            for (axis, value) in cell.iter().enumerate() {
                low[axis] = low[axis].min(*value);
                high[axis] = high[axis].max(value + 1);
            }
        }
    }
    for (axis, limit) in limits.iter().enumerate() {
        low[axis] = low[axis].min(*limit);
        high[axis] = high[axis].min(*limit).max(low[axis]);
    }
    Block {
        origin: low,
        extent: [0, 1, 2].map(|axis| high[axis] - low[axis]),
    }
}

fn flood(
    reader: &Channels,
    request: &MaskRequest<'_>,
    stroke: &MaskEdit,
    window: &Block,
    frame: u32,
    level: usize,
    cancel: &Cancel,
) -> Result<Mask, Fault> {
    let inspected = level_of(reader, level)?;
    let limits = inspected.extent();
    let limits = [limits.x(), limits.y(), limits.z()];
    let span = channel_span(reader, request.channel)?;
    let mut origin = window.origin;
    let mut extent = window.extent;
    for _ in 0..=WAND_GROWTH {
        let ranges = [
            origin[0]..origin[0] + extent[0],
            origin[1]..origin[1] + extent[1],
            origin[2]..origin[2] + extent[2],
        ];
        let data = reader
            .read_region(
                frame,
                level,
                request.channel,
                &ranges,
                &request
                    .drifts
                    .warps(frame, reader.pyramid().channel_count()),
                cancel,
            )
            .map_err(|error| Fault::external(error.to_string()))?;
        let region = grow(
            inspected,
            origin,
            extent,
            &values_of(&data),
            stroke.points()[0],
            stroke.tolerance(),
            span,
        );
        if !touches(&region, origin, extent) {
            return Ok(region);
        }
        let mut grown = [0u32; 3];
        for axis in 0..3 {
            let reach = (extent[axis] / 2).max(1);
            origin[axis] = origin[axis].saturating_sub(reach);
            grown[axis] = (extent[axis] + 2 * reach).min(limits[axis] - origin[axis]);
        }
        extent = grown;
    }
    Err(Fault::WandUnclosed)
}

fn values_of(data: &VoxelData) -> Vec<f32> {
    let mut values = vec![0.0f32; data.voxel_count()];
    data.write_values(&mut values);
    values
}

fn channel_span(reader: &Channels, channel: usize) -> Result<f32, Fault> {
    let intensity = reader
        .pyramid()
        .channels()
        .get(channel)
        .ok_or(Fault::ChannelMissing { channel })?
        .intensity();
    Ok((intensity.max() - intensity.min()).max(1.0e-6))
}

fn grow(
    level: Level,
    origin: [u32; 3],
    extent: [u32; 3],
    values: &[f32],
    seed: [f32; 3],
    tolerance: f32,
    span: f32,
) -> Mask {
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let continuous = level.voxel_of(seed);
    let start = [0, 1, 2].map(|axis| {
        (continuous[axis].floor() as i64 - i64::from(origin[axis]))
            .clamp(0, i64::from(extent[axis]) - 1) as usize
    });
    let mut mask = Mask::block(level, origin, extent);
    let stamp = [0, 1, 2].map(|axis| start[axis] + origin[axis] as usize);
    let seed_value = values[start[0] + width * (start[1] + height * start[2])];
    let reach = tolerance * span;
    if !(seed_value.is_finite() && reach.is_finite()) {
        return mask;
    }
    let mut visited = vec![false; values.len()];
    let mut frontier = vec![stamp];
    while let Some(cell) = frontier.pop() {
        let local = [0, 1, 2].map(|axis| cell[axis] - origin[axis] as usize);
        let index = local[0] + width * (local[1] + height * local[2]);
        if visited[index] {
            continue;
        }
        visited[index] = true;
        let delta = (values[index] - seed_value).abs();
        if !delta.is_finite() || delta > reach {
            continue;
        }
        mask.set(cell.map(|value| value as u32));
        for axis in 0..3 {
            for step in [-1i64, 1] {
                let next = cell[axis] as i64 + step;
                if next < 0 || next >= i64::from(origin[axis]) + i64::from(extent[axis]) {
                    continue;
                }
                let mut neighbour = cell;
                neighbour[axis] = next as usize;
                frontier.push(neighbour);
            }
        }
    }
    mask
}

fn touches(region: &Mask, origin: [u32; 3], extent: [u32; 3]) -> bool {
    region.cells().any(|cell| {
        (0..3).any(|axis| {
            let value = cell[axis] - origin[axis];
            value == 0 || value + 1 == extent[axis]
        })
    })
}

fn rebuild(
    reader: &Channels,
    level: usize,
    mask: &Mask,
    frame: u32,
    request: &MaskRequest<'_>,
    cancel: &Cancel,
) -> Result<SurfaceSet, Fault> {
    let inspected = level_of(reader, level)?;
    let origin = mask.origin();
    let extent = mask.extent();
    let voxels = extent
        .iter()
        .map(|value| u64::from(*value))
        .product::<u64>();
    if voxels > BLOCK_LIMIT {
        return Err(Fault::MaskRebuild { voxels });
    }
    let channels = reader.pyramid().channel_count();
    let no_data = reader.no_data();
    let mut builder = LabelBuilder::new(level, inspected, &no_data);
    let halo = trace_halo();
    let mut start = 0;
    while start < extent[2] {
        let core = SLAB.min(extent[2] - start);
        let low = start.saturating_sub(halo);
        let high = start
            .saturating_add(core)
            .saturating_add(halo)
            .min(extent[2]);
        let core_span = [extent[0], extent[1], core];
        let span = [extent[0], extent[1], high - low];
        let ranges = [
            origin[0]..origin[0] + extent[0],
            origin[1]..origin[1] + extent[1],
            origin[2] + low..origin[2] + high,
        ];
        let labels = labels(mask, origin, span, low);
        let warps = request.drifts.warps(frame, channels);
        let mut data = Vec::with_capacity(channels);
        for channel in 0..channels {
            data.push(
                reader
                    .read_region(frame, level, channel, &ranges, &warps, cancel)
                    .map_err(|error| Fault::external(error.to_string()))?,
            );
        }
        builder.push(LabelSlab {
            origin: [origin[0], origin[1], origin[2] + low],
            shift: [0, 0, start - low],
            core: core_span,
            extent: span,
            labels: &labels,
            channels: &data,
            truncated: &[],
        });
        start += core;
    }
    let built = builder.finish();
    built.ok_or(Fault::MaskClosed)
}

fn labels(mask: &Mask, origin: [u32; 3], extent: [u32; 3], start: u32) -> Vec<u32> {
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let mut labels = vec![0u32; width * height * extent[2] as usize];
    for cell in mask.cells() {
        let Some(z) = cell[2]
            .checked_sub(origin[2])
            .and_then(|value| value.checked_sub(start))
        else {
            continue;
        };
        if z >= extent[2] {
            continue;
        }
        let x = (cell[0] - origin[0]) as usize;
        let y = (cell[1] - origin[1]) as usize;
        labels[x + width * (y + height * z as usize)] = 1;
    }
    labels
}
