const TILE: u32 = 256u;

@group(1) @binding(0) var<storage, read_write> blocks: array<u32>;
@group(1) @binding(1) var<storage, read_write> wavefront: array<u32>;
@group(1) @binding(2) var<storage, read_write> control: Control;
@group(1) @binding(3) var<storage, read_write> span: vec4<u32>;

@group(2) @binding(0) var<storage, read_write> freeze_tiles: array<atomic<u32>>;
@group(2) @binding(1) var<storage, read_write> settle_states: array<u32>;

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
        let reused = running == control.count;
        write_control(running);
        span = vec4<u32>(select(min(freeze_tile_count(), GROUP_LIMIT), 0u, reused), 1u, 1u, 0u);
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
            if (index < capacity) {
                let source = tile_pixel(tile_width, origin, width, index);
                if (settle_states[source] < SETTLE_FROZEN) {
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
                wavefront[slot] = tile_pixel(tile_width, origin, width, index);
            }
            running = running + scan[63u];
            workgroupBarrier();
        }
    }
}
