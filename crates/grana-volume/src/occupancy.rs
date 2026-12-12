use crate::brick::{BRICK_APRON, BRICK_SIDE, CELL_AXIS, CELL_COUNT, CELL_SIDE};
use crate::voxel::UNIT_MAXIMUM;

pub(crate) const OCCUPANCY_LIMIT: f32 = UNIT_MAXIMUM;

pub const OCCUPANCY_COLUMN: usize = 1 + CELL_COUNT;

pub(crate) const OCCUPANCY_REACH: usize = CELL_SIDE as usize + 2 * BRICK_APRON as usize;

const _: () = {
    assert!(OCCUPANCY_REACH == (CELL_SIDE + 2 * BRICK_APRON) as usize);
    assert!(OCCUPANCY_COLUMN == 1 + (BRICK_SIDE / CELL_SIDE).pow(3) as usize);
    assert!(CELL_AXIS == (BRICK_SIDE / CELL_SIDE) as usize);
};

pub fn occupancy_shader() -> String {
    format!(
        "const CELL_SIDE: f32 = {};\nconst CELL_GRID: u32 = {}u;\nconst OCCUPANCY_COLUMN: u32 = {}u;\nconst OCCUPANCY_UNIT: f32 = {};",
        CELL_SIDE as f32,
        CELL_AXIS,
        OCCUPANCY_COLUMN,
        1.0 / OCCUPANCY_LIMIT,
    )
}
