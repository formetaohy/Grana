const TILE: u32 = 256u;

@group(1) @binding(0) var frozen_statistics: texture_2d<f32>;
@group(2) @binding(0) var<storage, read_write> blocks: array<u32>;
@group(2) @binding(1) var<storage, read_write> wavefront: array<u32>;
@group(2) @binding(2) var<storage, read_write> control: Control;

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

fn frozen_active(slot: u32) -> bool {
    if (frame.jitter.z < 0.5) {
        return true;
    }
    return textureLoad(frozen_statistics, wavefront_pixel(slot), 0).z < SETTLE_FROZEN;
}

fn write_control(count: u32) {
    control.x = max((count + MARCH_TILE - 1u) / MARCH_TILE, 1u);
    control.y = 1u;
    control.z = 1u;
    control.count = count;
}

@compute @workgroup_size(256)
fn wavefront_fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    let total = wavefront_pixel_count();
    if (index >= total) {
        return;
    }
    wavefront[index] = index;
    if (index == 0u) {
        write_control(total);
    }
}

@compute @workgroup_size(256)
fn wavefront_count(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let lane = id.x;
    if (lane == 0u) {
        atomicStore(&counted, 0u);
    }
    workgroupBarrier();
    let index = group.x * TILE + lane;
    if (index < wavefront_pixel_count() && frozen_active(index)) {
        atomicAdd(&counted, 1u);
    }
    workgroupBarrier();
    if (lane == 0u) {
        blocks[group.x] = atomicLoad(&counted);
    }
}

@compute @workgroup_size(256)
fn wavefront_scan(@builtin(local_invocation_id) id: vec3<u32>) {
    let lane = id.x;
    let total = wavefront_pixel_count();
    let blocks_total = (total + TILE - 1u) / TILE;
    var running = 0u;
    for (var chunk = 0u; chunk < blocks_total; chunk = chunk + TILE) {
        scan[lane] = 0u;
        let block = chunk + lane;
        if (block < blocks_total) {
            scan[lane] = blocks[block];
        }
        workgroupBarrier();
        tile_scan(lane);
        if (block < blocks_total) {
            blocks[block] = running + scan[lane] - blocks[block];
        }
        workgroupBarrier();
        running = running + scan[TILE - 1u];
        workgroupBarrier();
    }
    if (lane == 0u) {
        write_control(running);
    }
}

@compute @workgroup_size(256)
fn wavefront_compact(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let lane = id.x;
    let index = group.x * TILE + lane;
    var flag = 0u;
    if (index < wavefront_pixel_count() && frozen_active(index)) {
        flag = 1u;
    }
    scan[lane] = flag;
    workgroupBarrier();
    tile_scan(lane);
    let slot = blocks[group.x] + scan[lane] - flag;
    if (flag != 0u) {
        wavefront[slot] = index;
    }
}
