use crate::voxel::UNIT_MAXIMUM;
use crate::{BRICK_APRON, BRICK_SIDE, CELL_AXIS, CELL_COUNT, CELL_SIDE};

pub const OCCUPANCY_LIMIT: f32 = UNIT_MAXIMUM;

pub const OCCUPANCY_COLUMN: usize = 1 + CELL_COUNT;

pub const OCCUPANCY_REACH: usize = CELL_SIDE as usize + 2 * BRICK_APRON as usize;

const _: () = {
    assert!(OCCUPANCY_REACH == (CELL_SIDE + 2 * BRICK_APRON) as usize);
    assert!(OCCUPANCY_COLUMN == 1 + (BRICK_SIDE / CELL_SIDE).pow(3) as usize);
    assert!(CELL_AXIS == (BRICK_SIDE / CELL_SIDE) as usize);
};

pub fn occupancy_code(unit: f32) -> u16 {
    assert!(
        unit.is_finite() && (0.0..=1.0).contains(&unit),
        "an occupancy cell carries a unit fraction"
    );
    (unit * OCCUPANCY_LIMIT).round().clamp(0.0, OCCUPANCY_LIMIT) as u16
}

pub fn occupancy_unit(code: u16) -> f32 {
    f32::from(code) / OCCUPANCY_LIMIT
}

pub fn occupancy_floor(threshold: f32) -> f32 {
    assert!(
        threshold.is_finite() && (0.0..=1.0).contains(&threshold),
        "an occupancy threshold is a unit fraction"
    );
    let quantum = 1.0 / UNIT_MAXIMUM;
    let first = (threshold / quantum).ceil() * quantum;
    let code = occupancy_code(first.clamp(0.0, 1.0));
    (f32::from(code) - 1.0) / OCCUPANCY_LIMIT
}

pub fn occupancy_proven_empty(cells: &[f32], threshold: f32) -> bool {
    assert!(
        threshold.is_finite() && (0.0..=1.0).contains(&threshold),
        "an occupancy threshold is a unit fraction"
    );
    cells.iter().all(|&cell| {
        assert!(
            cell.is_finite() && (0.0..=1.0).contains(&cell),
            "an occupancy cell carries a unit fraction"
        );
        cell < threshold
    })
}

pub fn occupancy_shader() -> String {
    format!(
        "const CELL_SIDE: f32 = {};\nconst CELL_GRID: u32 = {}u;\nconst OCCUPANCY_COLUMN: u32 = {}u;\nconst OCCUPANCY_UNIT: f32 = {};\nconst OCCUPANCY_MASK: u32 = (1u << {}) - 1u;",
        CELL_SIDE as f32,
        CELL_AXIS,
        OCCUPANCY_COLUMN,
        1.0 / OCCUPANCY_LIMIT,
        crate::PACK_LIMIT,
    )
}

pub fn lod_shader() -> String {
    format!(
        "const BRICK_SIDE: f32 = {};\nconst PADDED_TEXEL: u32 = {}u;",
        BRICK_SIDE as f32,
        crate::PADDED_SIDE,
    )
}
