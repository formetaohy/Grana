const TILE: u32 = 256u;

@group(1) @binding(0) var<storage, read_write> live_count: array<atomic<u32>>;
@group(1) @binding(1) var<storage, read_write> wavefront: array<u32>;
@group(1) @binding(2) var<storage, read_write> control: Control;
@group(1) @binding(3) var<storage, read_write> invalidations: array<u32>;
@group(1) @binding(4) var<storage, read_write> tile_list: array<u32>;

@group(2) @binding(0) var<storage, read_write> freeze_tiles: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(2) @binding(2) var<storage, read_write> stream_counts: array<u32>;
@group(2) @binding(3) var<storage, read_write> stream_squares: array<vec4<f32>>;
@group(2) @binding(4) var<storage, read_write> march_states: array<MarchState>;

@group(3) @binding(0) var<storage, read> settle_first: array<vec4<f32>>;
@group(3) @binding(1) var<storage, read> settle_second: array<vec4<f32>>;

fn wavefront_slot(serial: u32) -> u32 {
    if (control.mode == CONTROL_IDENTITY) {
        return serial;
    }
    return wavefront[serial];
}

const COUNT_MASK: u32 = 0xffffu;
const COUNT_HALF: u32 = 16u;

fn stream_pair(slot: u32) -> vec2<u32> {
    let counts = stream_counts[slot];
    return vec2<u32>(counts & COUNT_MASK, (counts >> COUNT_HALF) & COUNT_MASK);
}

fn settle_error(slot: u32) -> f32 {
    let first = settle_first[slot];
    let second = settle_second[slot];
    return split_error(first, second, frame.settle.y, frame.settle.x, frame.flags.x > 0.5);
}

fn settle_mass(pixel: vec2<i32>) -> f32 {
    let slot = pixel_slot(pixel);
    let first = settle_first[slot];
    let second = settle_second[slot];
    return max(first.a, second.a);
}

fn settle_state(slot: u32) -> u32 {
    return atomicLoad(&settle_states[slot]) & SETTLE_STATE_MASK;
}

fn settle_mark(slot: u32, state: u32) {
    let held = atomicLoad(&settle_states[slot]) & (SETTLE_PROVEN | SETTLE_BLOCKED);
    atomicStore(&settle_states[slot], state | held);
}

const HALO_SIDE: u32 = FREEZE_TILE + 2u;

var<workgroup> halo: array<u32, HALO_SIDE * HALO_SIDE>;

fn certified(slot: u32) -> bool {
    let held = atomicLoad(&settle_states[slot]);
    if ((held & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
        return (held & SETTLE_CERTIFIED) != 0u;
    }
    return settle_mass(wavefront_pixel(slot)) <= 0.0
        && (held & SETTLE_PROVEN) != 0u
        && (held & SETTLE_BLOCKED) == 0u;
}

fn halo_slot(origin: vec2<u32>, at: u32) -> u32 {
    let width = wavefront_width();
    let height = wavefront_height();
    let x = clamp(i32(origin.x) + i32(at % HALO_SIDE) - 1, 0, i32(width) - 1);
    let y = clamp(i32(origin.y) + i32(at / HALO_SIDE) - 1, 0, i32(height) - 1);
    return u32(y) * width + u32(x);
}

fn halo_clear(origin: vec2<u32>, index: u32, tile_width: u32) -> bool {
    let column = index % tile_width;
    let row = index / tile_width;
    for (var down = 0u; down < 3u; down = down + 1u) {
        for (var across = 0u; across < 3u; across = across + 1u) {
            if (halo[(row + down) * HALO_SIDE + column + across] == 0u) {
                return false;
            }
        }
    }
    return true;
}

fn settle_freeze(slot: u32, pixel: vec2<i32>, empty: bool) {
    let held = atomicLoad(&settle_states[slot]);
    if ((held & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
        return;
    }
    let first = settle_first[slot];
    let second = settle_second[slot];
    let pair = stream_pair(slot);
    let tolerance = frame.settle.z;
    let seen = evidenced(
        first,
        second,
        stream_squares[slot * 4u].rgb,
        stream_squares[slot * 4u + 2u].rgb,
        f32(pair.x),
        f32(pair.y),
        frame.settle.x,
        tolerance,
    );
    if (empty
        && seen
        && settle_mass(pixel) <= 0.0
        && (held & SETTLE_PROVEN) != 0u
        && (held & SETTLE_BLOCKED) == 0u) {
        atomicStore(&settle_states[slot], SETTLE_FROZEN | SETTLE_PROVEN | SETTLE_CERTIFIED);
        atomicAdd(&freeze_tiles[freeze_tile_index(slot)], 1u);
        return;
    }
    if (min(pair.x, pair.y) < u32(SETTLE_STREAM)) {
        return;
    }
    let tiled = freeze_tile_index(slot);
    let error = settle_error(slot);
    if (error <= tolerance) {
        if (settle_mass(pixel) <= 0.0 || !seen) {
            settle_mark(slot, SETTLE_LIVE);
            return;
        } else if (standard_error(
            first,
            second,
            stream_squares[slot * 4u],
            stream_squares[slot * 4u + 1u].rgb,
            stream_squares[slot * 4u + 2u],
            stream_squares[slot * 4u + 3u].rgb,
            f32(pair.x),
            f32(pair.y),
            frame.settle.y,
            frame.settle.x,
            frame.flags.x > 0.5,
        ) > tolerance) {
            settle_mark(slot, SETTLE_LIVE);
            return;
        }
        let was = held & SETTLE_STATE_MASK;
        if (was < SETTLE_CANDIDATE) {
            settle_mark(slot, SETTLE_CANDIDATE);
            return;
        }
        let documented = certified(slot);
        settle_mark(slot, SETTLE_FROZEN);
        if (documented) {
            atomicOr(&settle_states[slot], SETTLE_CERTIFIED);
        }
        atomicAdd(&freeze_tiles[tiled], 1u);
        return;
    }
    settle_mark(slot, SETTLE_LIVE);
}

fn write_control(count: u32, mode: u32, instances: u32) {
    control.x = clamp((count + MARCH_TILE - 1u) / MARCH_TILE, 1u, GROUP_LIMIT);
    control.y = 1u;
    control.z = 1u;
    control.count = count;
    control.mode = mode;
    control.draw_vertices = 4u;
    control.draw_instances = instances;
    control.draw_first = 0u;
    control.draw_base = 0u;
}

@compute @workgroup_size(1)
fn wavefront_fill() {
    write_control(
        wavefront_pixel_count(),
        CONTROL_IDENTITY,
        freeze_tile_count(),
    );
}

@compute @workgroup_size(1)
fn wavefront_reset() {
    atomicStore(&live_count[0], 0u);
    atomicStore(&live_count[1], 0u);
}

@compute @workgroup_size(1)
fn wavefront_finalize() {
    write_control(
        atomicLoad(&live_count[0]),
        CONTROL_COMPACTED,
        atomicLoad(&live_count[1]),
    );
}

@compute @workgroup_size(64)
fn wavefront_invalidate(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let across = freeze_tile_count_x();
    let width = wavefront_width();
    for (var tile = group.x; tile < freeze_tile_count(); tile = tile + groups.x) {
        if (invalidations[tile] == 0u) {
            continue;
        }
        let origin = vec2<u32>(tile % across, tile / across) * FREEZE_TILE;
        let capacity = freeze_tile_capacity(tile);
        let tile_width = min(FREEZE_TILE, width - origin.x);
        for (var index = id.x; index < capacity; index = index + 64u) {
            let source = tile_pixel(tile_width, origin, width, index);
            stream_counts[source] = 0u;
            atomicStore(&settle_states[source], SETTLE_LIVE);
            march_states[source] = fresh_march();
        }
        atomicStore(&freeze_tiles[tile], 0u);
    }
}

@compute @workgroup_size(64)
fn wavefront_reunite(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * 64u;
    for (var slot = id.x; slot < arrayLength(&settle_states); slot = slot + stride) {
        let held = atomicLoad(&settle_states[slot]);
        if ((held & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
            continue;
        }
        atomicStore(&settle_states[slot], SETTLE_LIVE);
        march_states[slot] = fresh_march();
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

var<workgroup> scan: array<u32, 64>;
var<workgroup> flags: array<u32, 256>;
var<workgroup> offsets: array<u32, 256>;
var<workgroup> reserved: array<u32, 2>;

fn tile_scan_small(lane: u32) {
    for (var shift = 1u; shift < 64u; shift = shift << 1u) {
        var gathered = 0u;
        if (lane >= shift) {
            gathered = scan[lane - shift];
        }
        workgroupBarrier();
        scan[lane] = scan[lane] + gathered;
        workgroupBarrier();
    }
}

@compute @workgroup_size(64)
fn wavefront_compact(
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
        for (var at = id.x; at < HALO_SIDE * HALO_SIDE; at = at + 64u) {
            halo[at] = select(0u, 1u, certified(halo_slot(origin, at)));
        }
        workgroupBarrier();
        for (var index = id.x; index < capacity; index = index + 64u) {
            let source = tile_pixel(tile_width, origin, width, index);
            settle_freeze(
                source,
                wavefront_pixel(source),
                halo_clear(origin, index, tile_width),
            );
        }
        workgroupBarrier();
        if (tile_frozen(tile)) {
            continue;
        }
        if (id.x == 0u) {
            reserved[1] = atomicAdd(&live_count[1], 1u);
        }
        workgroupBarrier();
        if (id.x == 0u) {
            tile_list[reserved[1]] = tile;
        }
        workgroupBarrier();
        if (tile_full_live(tile)) {
            if (id.x == 0u) {
                reserved[0] = atomicAdd(&live_count[0], capacity);
            }
            workgroupBarrier();
            let base = reserved[0];
            workgroupBarrier();
            for (var index = id.x; index < capacity; index = index + 64u) {
                wavefront[base + index] = tile_pixel(tile_width, origin, width, index);
            }
            workgroupBarrier();
            continue;
        }
        var running = 0u;
        for (var round = 0u; round * 64u < capacity; round = round + 1u) {
            let index = round * 64u + id.x;
            var flag = 0u;
            if (index < capacity) {
                let source = tile_pixel(tile_width, origin, width, index);
                if ((atomicLoad(&settle_states[source]) & SETTLE_STATE_MASK) < SETTLE_FROZEN) {
                    flag = 1u;
                }
                flags[index] = flag;
            }
            scan[id.x] = flag;
            workgroupBarrier();
            tile_scan_small(id.x);
            if (index < capacity) {
                offsets[index] = running + scan[id.x];
            }
            running = running + scan[63u];
            workgroupBarrier();
        }
        if (running == 0u) {
            workgroupBarrier();
            continue;
        }
        if (id.x == 0u) {
            reserved[0] = atomicAdd(&live_count[0], running);
        }
        workgroupBarrier();
        let base = reserved[0];
        workgroupBarrier();
        for (var round = 0u; round * 64u < capacity; round = round + 1u) {
            let index = round * 64u + id.x;
            if (index < capacity && flags[index] != 0u) {
                let source = tile_pixel(tile_width, origin, width, index);
                wavefront[base + offsets[index] - 1u] = source;
            }
        }
        workgroupBarrier();
    }
}
