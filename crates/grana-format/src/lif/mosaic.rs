use std::path::Path;

use crate::lif::Error;
use crate::lif::xml::TileScan;

#[derive(Clone, Debug)]
pub(crate) struct Placement {
    pub(crate) index: u32,
    pub(crate) x_px: u32,
    pub(crate) y_px: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct Layout {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) placements: Vec<Placement>,
}

const MAX_CANVAS_PIXELS: u64 = 1 << 34;

pub(crate) fn layout(
    path: &Path,
    name: &str,
    tile_count: u32,
    tile_width: u32,
    tile_height: u32,
    steps_m: Option<(f64, f64)>,
    scan: Option<&TileScan>,
) -> Result<Layout, Error> {
    let fault =
        |detail: String| crate::error::Error::metadata(crate::error::Format::Lif, path, detail);
    let Some(scan) = scan else {
        return Err(fault(format!(
            "image '{name}' declares {tile_count} mosaic tiles but carries no tile scan"
        )));
    };
    if scan.tiles.len() != tile_count as usize {
        return Err(fault(format!(
            "image '{name}' declares {tile_count} mosaic tiles but its tile scan lists {}",
            scan.tiles.len()
        )));
    }
    if let Some((step_x, step_y)) = steps_m
        && let Some(offsets) = stage_offsets(scan, step_x, step_y)
        && let Some(made) = from_offsets(tile_width, tile_height, &offsets)
    {
        return Ok(made);
    }
    if let Some(offsets) = field_offsets(scan, tile_width, tile_height)
        && let Some(made) = from_offsets(tile_width, tile_height, &offsets)
    {
        return Ok(made);
    }
    Err(fault(format!(
        "image '{name}' declares {tile_count} mosaic tiles but no tile position determines their layout"
    )))
}

fn from_offsets(tile_width: u32, tile_height: u32, offsets: &[(u64, u64)]) -> Option<Layout> {
    let max_x = offsets.iter().map(|offset| offset.0).max()?;
    let max_y = offsets.iter().map(|offset| offset.1).max()?;
    let width = u32::try_from(max_x.checked_add(u64::from(tile_width))?).ok()?;
    let height = u32::try_from(max_y.checked_add(u64::from(tile_height))?).ok()?;
    if u64::from(width) * u64::from(height) > MAX_CANVAS_PIXELS {
        return None;
    }
    let placements = offsets
        .iter()
        .enumerate()
        .map(|(index, &(x, y))| {
            Some(Placement {
                index: u32::try_from(index).ok()?,
                x_px: u32::try_from(x).ok()?,
                y_px: u32::try_from(y).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Layout {
        width,
        height,
        placements,
    })
}

fn stage_offsets(scan: &TileScan, step_x_m: f64, step_y_m: f64) -> Option<Vec<(u64, u64)>> {
    if !(step_x_m.is_finite() && step_y_m.is_finite() && step_x_m > 0.0 && step_y_m > 0.0) {
        return None;
    }
    let mut points = Vec::with_capacity(scan.tiles.len());
    for tile in &scan.tiles {
        let pos_x = tile.pos_x?;
        let pos_y = tile.pos_y?;
        let x = if scan.flip_x { -pos_x } else { pos_x };
        let y = if scan.flip_y { -pos_y } else { pos_y };
        points.push(if scan.swap_xy { (y, x) } else { (x, y) });
    }
    if points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
        return None;
    }
    let min_x = points
        .iter()
        .map(|point| point.0)
        .fold(f64::INFINITY, f64::min);
    let min_y = points
        .iter()
        .map(|point| point.1)
        .fold(f64::INFINITY, f64::min);
    let offsets: Vec<(u64, u64)> = points
        .iter()
        .map(|&(x, y)| {
            let ox = (x - min_x) / step_x_m;
            let oy = (y - min_y) / step_y_m;
            let ox = (ox + 0.5).floor();
            let oy = (oy + 0.5).floor();
            ((0.0..4.0e9).contains(&ox) && (0.0..4.0e9).contains(&oy))
                .then_some((ox as u64, oy as u64))
        })
        .collect::<Option<Vec<_>>>()?;
    let distinct_fields = scan
        .tiles
        .iter()
        .any(|tile| tile.field_x != scan.tiles[0].field_x || tile.field_y != scan.tiles[0].field_y);
    if distinct_fields && offsets.iter().all(|offset| *offset == offsets[0]) {
        return None;
    }
    Some(offsets)
}

fn field_offsets(scan: &TileScan, tile_width: u32, tile_height: u32) -> Option<Vec<(u64, u64)>> {
    let mut fields = Vec::with_capacity(scan.tiles.len());
    for tile in &scan.tiles {
        fields.push((tile.field_x?, tile.field_y?));
    }
    let min_fx = fields.iter().map(|field| field.0).min()?;
    let min_fy = fields.iter().map(|field| field.1).min()?;
    let max_fx = fields.iter().map(|field| field.0).max()?;
    let max_fy = fields.iter().map(|field| field.1).max()?;
    fields
        .iter()
        .map(|&(field_x, field_y)| {
            let gx = if scan.flip_x {
                max_fx.checked_sub(field_x)?
            } else {
                field_x.checked_sub(min_fx)?
            };
            let gy = if scan.flip_y {
                max_fy.checked_sub(field_y)?
            } else {
                field_y.checked_sub(min_fy)?
            };
            let (gx, gy) = if scan.swap_xy { (gy, gx) } else { (gx, gy) };
            let gx = u64::try_from(gx).ok()?;
            let gy = u64::try_from(gy).ok()?;
            Some((
                gx.checked_mul(u64::from(tile_width))?,
                gy.checked_mul(u64::from(tile_height))?,
            ))
        })
        .collect()
}
