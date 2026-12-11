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
    tile_count: u32,
    tile_width: u32,
    tile_height: u32,
    step_x_m: Option<f64>,
    step_y_m: Option<f64>,
    scan: Option<&TileScan>,
) -> Layout {
    let count = tile_count.max(1) as usize;
    if let Some(scan) = scan.filter(|scan| scan.tiles.len() == count) {
        if let (Some(step_x), Some(step_y)) = (step_x_m, step_y_m)
            && let Some(offsets) = stage_offsets(scan, step_x, step_y)
            && let Some(made) = from_offsets(tile_width, tile_height, &offsets)
        {
            return made;
        }
        if let Some(offsets) = field_offsets(scan, tile_width, tile_height)
            && let Some(made) = from_offsets(tile_width, tile_height, &offsets)
        {
            return made;
        }
    }
    let offsets: Vec<(u64, u64)> = (0..count as u64)
        .map(|index| (index * u64::from(tile_width), 0))
        .collect();
    from_offsets(tile_width, tile_height, &offsets).unwrap_or(Layout {
        width: tile_width,
        height: tile_height,
        placements: vec![Placement {
            index: 0,
            x_px: 0,
            y_px: 0,
        }],
    })
}

fn from_offsets(tile_width: u32, tile_height: u32, offsets: &[(u64, u64)]) -> Option<Layout> {
    let max_x = offsets.iter().map(|offset| offset.0).max()?;
    let max_y = offsets.iter().map(|offset| offset.1).max()?;
    let width = u32::try_from(max_x.checked_add(u64::from(tile_width))?).ok()?;
    let height = u32::try_from(max_y.checked_add(u64::from(tile_height))?).ok()?;
    if u64::from(width) * u64::from(height) > MAX_CANVAS_PIXELS {
        return None;
    }
    let tiles_area = offsets.len() as u64 * u64::from(tile_width) * u64::from(tile_height);
    if u64::from(width) * u64::from(height) > tiles_area.saturating_mul(64).max(1) {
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
    let points: Vec<(f64, f64)> = scan
        .tiles
        .iter()
        .map(|tile| {
            let x = if scan.flip_x { -tile.pos_x } else { tile.pos_x };
            let y = if scan.flip_y { -tile.pos_y } else { tile.pos_y };
            if scan.swap_xy { (y, x) } else { (x, y) }
        })
        .collect();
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
    let min_fx = scan.tiles.iter().map(|tile| tile.field_x).min()?;
    let min_fy = scan.tiles.iter().map(|tile| tile.field_y).min()?;
    let max_fx = scan.tiles.iter().map(|tile| tile.field_x).max()?;
    let max_fy = scan.tiles.iter().map(|tile| tile.field_y).max()?;
    scan.tiles
        .iter()
        .map(|tile| {
            let gx = if scan.flip_x {
                max_fx.checked_sub(tile.field_x)?
            } else {
                tile.field_x.checked_sub(min_fx)?
            };
            let gy = if scan.flip_y {
                max_fy.checked_sub(tile.field_y)?
            } else {
                tile.field_y.checked_sub(min_fy)?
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
