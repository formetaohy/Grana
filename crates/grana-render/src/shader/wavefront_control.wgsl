struct Control {
    x: u32,
    y: u32,
    z: u32,
}

struct MarchState {
    cursor: f32,
    edge: f32,
    depth: f32,
    spent: u32,
    epoch: u32,
    flags: u32,
    proven: u32,
    row: u32,
}

fn fresh_march() -> MarchState {
    var state: MarchState;
    state.cursor = 0.0;
    state.edge = 0.0;
    state.depth = 0.0;
    state.spent = 0u;
    state.epoch = 0u;
    state.flags = 0u;
    state.proven = 0u;
    state.row = 0xffffffffu;
    return state;
}

const MARCH_TILE: u32 = 64u;

const RAY_LIMIT: u32 = 4u;

fn ray_slots() -> u32 {
    return clamp(frame.lane.y, 1u, RAY_LIMIT);
}

fn ray_slots_uniform() -> u32 {
    return ray_slots();
}

const RAY_CONSUMED: u32 = 0u;

const RAY_EPOCH: u32 = 0x7fffffffu;

const GROUP_LIMIT: u32 = 65535u;

const INVALIDATION_TILE: u32 = 16u;

fn wavefront_pixel_count() -> u32 {
    return u32(frame.viewport.z + 0.5) * u32(frame.viewport.w + 0.5);
}

fn wavefront_width() -> u32 {
    return u32(frame.viewport.z + 0.5);
}

fn wavefront_height() -> u32 {
    return u32(frame.viewport.w + 0.5);
}

fn wavefront_pixel(slot: u32) -> vec2<i32> {
    let width = wavefront_width();
    let local = vec2<u32>(slot % width, slot / width);
    return vec2<i32>(frame.viewport.xy + vec2<f32>(local));
}

fn invalidation_tile_count_x() -> u32 {
    return (wavefront_width() + INVALIDATION_TILE - 1u) / INVALIDATION_TILE;
}

fn invalidation_tile_count() -> u32 {
    let across = invalidation_tile_count_x();
    let down = (wavefront_height() + INVALIDATION_TILE - 1u) / INVALIDATION_TILE;
    return across * down;
}

fn invalidation_tile_capacity(tile: u32) -> u32 {
    let across = invalidation_tile_count_x();
    let at = vec2<u32>(tile % across, tile / across) * INVALIDATION_TILE;
    let width = min(INVALIDATION_TILE, wavefront_width() - at.x);
    let height = min(INVALIDATION_TILE, wavefront_height() - at.y);
    return width * height;
}

fn invalidation_tile_pixel(tile_width: u32, origin: vec2<u32>, width: u32, index: u32) -> u32 {
    return (origin.y + index / tile_width) * width + origin.x + index % tile_width;
}
