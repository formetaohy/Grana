const TILE: u32 = 256u;

@group(1) @binding(0) var<storage, read_write> blocks: array<u32>;
@group(1) @binding(1) var<storage, read_write> wavefront: array<u32>;
@group(1) @binding(2) var<storage, read_write> control: Control;
@group(1) @binding(3) var<storage, read_write> span: vec4<u32>;

@group(2) @binding(0) var<storage, read_write> freeze_tiles: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(2) @binding(2) var<storage, read_write> stream_counts: array<u32>;
@group(2) @binding(3) var<storage, read_write> stream_squares: array<vec2<f32>>;

@group(3) @binding(0) var settle_first: texture_2d<f32>;
@group(3) @binding(1) var settle_second: texture_2d<f32>;

const SETTLE_ZERO: u32 = 128u;
const SETTLE_HITS: f32 = 8.0;
const COUNT_MASK: u32 = 0xffffu;
const COUNT_HALF: u32 = 16u;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn stream_pair(slot: u32) -> vec2<u32> {
    let counts = stream_counts[slot];
    return vec2<u32>(counts & COUNT_MASK, (counts >> COUNT_HALF) & COUNT_MASK);
}

fn settle_error(pixel: vec2<i32>) -> f32 {
    let first = textureLoad(settle_first, pixel, 0);
    let second = textureLoad(settle_second, pixel, 0);
    return split_error(first, second, frame.settle.y, frame.settle.x);
}

fn settle_support(pixel: vec2<i32>, pair: vec2<u32>, slot: u32) -> f32 {
    let first = textureLoad(settle_first, pixel, 0);
    let second = textureLoad(settle_second, pixel, 0);
    let squares = stream_squares[slot];
    var support = 1.0e30;
    if (squares.x > 0.0 && pair.x > 0u) {
        let mean_first = max(dot(max(first.rgb, vec3<f32>(0.0)), LUMA), 0.0);
        support = min(support, f32(pair.x) * mean_first * mean_first / squares.x);
    }
    if (squares.y > 0.0 && pair.y > 0u) {
        let mean_second = max(dot(max(second.rgb, vec3<f32>(0.0)), LUMA), 0.0);
        support = min(support, f32(pair.y) * mean_second * mean_second / squares.y);
    }
    return support;
}

fn settle_mass(pixel: vec2<i32>) -> f32 {
    let first = textureLoad(settle_first, pixel, 0);
    let second = textureLoad(settle_second, pixel, 0);
    return max(first.a, second.a);
}

fn settle_freeze(slot: u32, pixel: vec2<i32>) {
    if (atomicLoad(&settle_states[slot]) >= SETTLE_FROZEN) {
        return;
    }
    let pair = stream_pair(slot);
    if (min(pair.x, pair.y) < u32(SETTLE_STREAM)) {
        return;
    }
    let tiled = freeze_tile_index(slot);
    let error = settle_error(pixel);
    let tolerance = frame.settle.z;
    if (error <= tolerance) {
        if (settle_mass(pixel) <= 0.0) {
            if (min(pair.x, pair.y) < SETTLE_ZERO) {
                atomicStore(&settle_states[slot], SETTLE_LIVE);
                return;
            }
        } else if (settle_support(pixel, pair, slot) < SETTLE_HITS) {
            atomicStore(&settle_states[slot], SETTLE_LIVE);
            return;
        }
        let was = atomicLoad(&settle_states[slot]);
        if (was < SETTLE_CANDIDATE) {
            atomicStore(&settle_states[slot], SETTLE_CANDIDATE);
            return;
        }
        atomicStore(&settle_states[slot], SETTLE_FROZEN);
        atomicAdd(&freeze_tiles[tiled], 1u);
        return;
    }
    atomicStore(&settle_states[slot], SETTLE_LIVE);
}

var<workgroup> scan: array<u32, TILE>;
var<workgroup> counted: atomic<u32>;

fn tile_scan(lane: u32) {
    for (var shift = 1u; shift < TILE; shift = shift << 1u) {
        var gathered = 0u;
        if (lane >= shift) {
            gathered = scan[lane - shift];
        }
        workgroupBarrier();
        scan[lane] = scan[lane] + gathered;
        workgroupBarrier();
    }
}

fn write_control(count: u32) {
    control.x = clamp((count + MARCH_TILE - 1u) / MARCH_TILE, 1u, GROUP_LIMIT);
    control.y = 1u;
    control.z = 1u;
    control.count = count;
}

@compute @workgroup_size(256)
fn wavefront_fill(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    if (id.x == 0u) {
        write_control(wavefront_pixel_count());
    }
    let total = wavefront_pixel_count();
    let stride = groups.x * 256u;
    for (var index = id.x; index < total; index = index + stride) {
        wavefront[index] = index;
    }
}

fn tile_live(tile: u32) -> bool {
    return atomicLoad(&freeze_tiles[tile]) < freeze_tile_capacity(tile);
}

fn tile_live_count(tile: u32) -> u32 {
    return freeze_tile_capacity(tile) - atomicLoad(&freeze_tiles[tile]);
}

@compute @workgroup_size(256)
fn wavefront_scan(@builtin(local_invocation_id) id: vec3<u32>) {
    let lane = id.x;
    let tiles = freeze_tile_count();
    var running = 0u;
    for (var chunk = 0u; chunk < tiles; chunk = chunk + TILE) {
        var live = 0u;
        let tile = chunk + lane;
        if (tile < tiles && tile_live(tile)) {
            live = tile_live_count(tile);
        }
        scan[lane] = live;
        workgroupBarrier();
        tile_scan(lane);
        if (tile < tiles) {
            blocks[tile] = running + scan[lane] - live;
        }
        workgroupBarrier();
        running = running + scan[TILE - 1u];
        workgroupBarrier();
    }
    if (lane == 0u) {
        write_control(running);
        span = vec4<u32>(min(freeze_tile_count(), GROUP_LIMIT), 1u, 1u, 0u);
    }
}

fn tile_frozen(tile: u32) -> bool {
    return atomicLoad(&freeze_tiles[tile]) >= freeze_tile_capacity(tile);
}

fn tile_full_live(tile: u32) -> bool {
    return atomicLoad(&freeze_tiles[tile]) == 0u;
}

fn tile_pixel(tile_width: u32, origin: vec2<u32>, width: u32, index: u32) -> u32 {
    return (origin.y + index / tile_width) * width + origin.x + index % tile_width;
}

@compute @workgroup_size(64)
fn wavefront_evaluate(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let across = freeze_tile_count_x();
    let width = wavefront_width();
    for (var tile = group.x; tile < freeze_tile_count(); tile = tile + groups.x) {
        if (tile_frozen(tile)) {
            continue;
        }
        let origin = vec2<u32>(tile % across, tile / across) * FREEZE_TILE;
        let capacity = freeze_tile_capacity(tile);
        let tile_width = min(FREEZE_TILE, width - origin.x);
        for (var index = id.x; index < capacity; index = index + 64u) {
            let source = tile_pixel(tile_width, origin, width, index);
            settle_freeze(source, wavefront_pixel(source));
        }
    }
}

@compute @workgroup_size(64)
fn wavefront_expand(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let across = freeze_tile_count_x();
    let width = wavefront_width();
    for (var tile = group.x; tile < freeze_tile_count(); tile = tile + groups.x) {
        let origin = vec2<u32>(tile % across, tile / across) * FREEZE_TILE;
        let capacity = freeze_tile_capacity(tile);
        if (tile_frozen(tile)) {
            continue;
        }
        let tile_width = min(FREEZE_TILE, width - origin.x);
        let base = blocks[tile];
        if (tile_full_live(tile)) {
            for (var index = id.x; index < capacity; index = index + 64u) {
                wavefront[base + index] = tile_pixel(tile_width, origin, width, index);
            }
            continue;
        }
        var running = 0u;
        for (var round = 0u; round * 64u < capacity; round = round + 1u) {
            let index = round * 64u + id.x;
            var flag = 0u;
            var source = 0u;
            if (index < capacity) {
                source = tile_pixel(tile_width, origin, width, index);
                if (atomicLoad(&settle_states[source]) < SETTLE_FROZEN) {
                    flag = 1u;
                }
            }
            scan[id.x] = flag;
            workgroupBarrier();
            for (var shift = 1u; shift < 64u; shift = shift << 1u) {
                var gathered = 0u;
                if (id.x >= shift) {
                    gathered = scan[id.x - shift];
                }
                workgroupBarrier();
                scan[id.x] = scan[id.x] + gathered;
                workgroupBarrier();
            }
            let slot = base + running + scan[id.x] - flag;
            if (flag != 0u) {
                wavefront[slot] = source;
            }
            running = running + scan[63u];
            workgroupBarrier();
        }
    }
}
