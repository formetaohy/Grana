@group(4) @binding(0) var<storage, read> occupied: array<u32>;

fn occupancy_word(slot: u32, word: u32) -> u32 {
    return occupied[slot * OCCUPANCY_COLUMN + word];
}

fn occupancy_value(word: u32) -> f32 {
    return f32(word & 0xffffu) * OCCUPANCY_UNIT;
}

fn occupied_brick(slot: u32) -> bool {
    return occupancy_value(occupancy_word(slot, 0u)) >= frame.occupancy.x;
}

fn occupied_cell(slot: u32, cell: u32) -> bool {
    return occupancy_value(occupancy_word(slot, 1u + cell)) >= frame.occupancy.x;
}
