struct SplatInstance {
    center: vec4<f32>,
    sigma: vec4<f32>,
}

struct SplatAppearance {
    color: vec4<f32>,
}

struct InstanceArgs {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

struct SlotBase {
    slot: vec4<u32>,
}

@group(1) @binding(0) var<storage, read> splats: array<SplatInstance>;
@group(1) @binding(1) var<storage, read_write> order: array<u32>;
@group(1) @binding(2) var<storage, read> appearances: array<SplatAppearance>;
@group(1) @binding(3) var<storage, read_write> tallies: array<u32>;
@group(1) @binding(5) var<storage, read_write> args: InstanceArgs;
@group(1) @binding(6) var<uniform> base: SlotBase;

const SPLAT_REACH: f32 = 3.0;
const TILE: u32 = 256u;

var<workgroup> scan: array<u32, TILE>;
var<workgroup> counted: atomic<u32>;

fn outside_sphere(center: vec3<f32>, radius: f32) -> bool {
    for (var index = 0u; index < 6u; index += 1u) {
        let plane = frame.planes[index];
        if (dot(plane.xyz, center) + plane.w < -radius) {
            return true;
        }
    }
    return false;
}

fn instances() -> u32 {
    return min(base.slot.y, arrayLength(&splats));
}

fn visible(index: u32) -> bool {
    let look = appearances[index];
    if (look.color.a <= 0.0) {
        return false;
    }
    let data = splats[index];
    let widest = max(data.sigma.x, max(data.sigma.y, data.sigma.z));
    let reach = SPLAT_REACH * widest;
    return !outside_sphere(data.center.xyz, reach) && !outside_region_sphere(data.center.xyz, reach);
}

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

@compute @workgroup_size(256)
fn splat_count(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let lane = id.x;
    if (lane == 0u) {
        atomicStore(&counted, 0u);
    }
    workgroupBarrier();
    let index = group.x * TILE + lane;
    if (index < instances() && visible(index)) {
        atomicAdd(&counted, 1u);
    }
    workgroupBarrier();
    if (lane == 0u) {
        tallies[group.x] = atomicLoad(&counted);
    }
}

@compute @workgroup_size(256)
fn splat_scan(@builtin(local_invocation_id) id: vec3<u32>) {
    let lane = id.x;
    let blocks = (instances() + TILE - 1u) / TILE;
    var running = 0u;
    for (var chunk = 0u; chunk < blocks; chunk = chunk + TILE) {
        scan[lane] = 0u;
        let block = chunk + lane;
        if (block < blocks) {
            scan[lane] = tallies[block];
        }
        workgroupBarrier();
        tile_scan(lane);
        if (block < blocks) {
            tallies[block] = running + scan[lane] - tallies[block];
        }
        workgroupBarrier();
        running = running + scan[TILE - 1u];
        workgroupBarrier();
    }
    if (lane == 0u) {
        atomicStore(&args.instance_count, running);
    }
}

@compute @workgroup_size(256)
fn splat_compact(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let lane = id.x;
    let index = group.x * TILE + lane;
    var flag = 0u;
    if (index < instances() && visible(index)) {
        flag = 1u;
    }
    scan[lane] = flag;
    workgroupBarrier();
    tile_scan(lane);
    let slot = tallies[group.x] + scan[lane] - flag;
    if (flag != 0u) {
        order[slot] = index;
    }
}
