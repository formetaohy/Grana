struct ObjectData {
    center_radius: vec4<f32>,
    minimum: vec4<f32>,
    extent: vec4<f32>,
    first_index: u32,
    index_count: u32,
    reserved: vec2<u32>,
}

struct StyleData {
    color: vec4<f32>,
    flags: vec4<f32>,
    surface: vec4<f32>,
}

struct IndexedArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

struct Counters {
    counts: array<atomic<u32>, 4>,
}

const REGIONS: u32 = 4u;
const OPAQUE: u32 = 0u;
const LAYER: u32 = 1u;
const PICK: u32 = 2u;
const SHADOW: u32 = 3u;
const TILE: u32 = 256u;

@group(1) @binding(0) var<storage, read> objects: array<ObjectData>;
@group(2) @binding(0) var<storage, read> styles: array<StyleData>;
@group(3) @binding(0) var<storage, read_write> args: array<IndexedArgs>;
@group(3) @binding(1) var<storage, read_write> counters: Counters;
@group(3) @binding(2) var<storage, read_write> tallies: array<vec4<u32>>;

var<workgroup> scan: array<vec4<u32>, 256>;

fn outside_sphere(center: vec3<f32>, radius: f32) -> bool {
    for (var index = 0u; index < 6u; index += 1u) {
        let plane = frame.planes[index];
        if (dot(plane.xyz, center) + plane.w < -radius) {
            return true;
        }
    }
    return false;
}

fn inside_view(center: vec3<f32>, radius: f32) -> bool {
    return !outside_sphere(center, radius) && !outside_region_sphere(center, radius);
}

fn evaluate(index: u32) -> vec4<u32> {
    let object = objects[index];
    var flag = vec4<u32>(0u, 0u, 0u, 0u);
    if (object.index_count == 0u) {
        return flag;
    }
    let style = styles[index];
    if (style.flags.x < 0.5) {
        return flag;
    }
    if (frame.march.y > 0.0) {
        flag.w = 1u;
    }
    if (!inside_view(object.center_radius.xyz, object.center_radius.w)) {
        return flag;
    }
    flag.x = select(1u, 0u, style.flags.z < 0.5);
    flag.y = select(0u, 1u, style.flags.z < 0.5);
    flag.z = 1u;
    return flag;
}

fn publish(index: u32, kind: u32, slot: u32) {
    let capacity = arrayLength(&args) / REGIONS;
    let object = objects[index];
    args[kind * capacity + slot] = IndexedArgs(
        object.index_count,
        1u,
        object.first_index,
        0,
        0u,
    );
}

fn tile_scan(lane: u32) {
    for (var shift = 1u; shift < TILE; shift = shift << 1u) {
        var gathered = vec4<u32>(0u, 0u, 0u, 0u);
        if (lane >= shift) {
            gathered = scan[lane - shift];
        }
        workgroupBarrier();
        scan[lane] = scan[lane] + gathered;
        workgroupBarrier();
    }
}

@compute @workgroup_size(256)
fn mesh_tally(@builtin(local_invocation_id) id: vec3<u32>) {
    let lane = id.x;
    let total = arrayLength(&objects);
    let blocks = (total + TILE - 1u) / TILE;
    for (var index = lane; index < blocks; index = index + TILE) {
        var count = vec4<u32>(0u, 0u, 0u, 0u);
        let first = index * TILE;
        let last = min(first + TILE, total);
        for (var object = first; object < last; object = object + 1u) {
            count = count + evaluate(object);
        }
        tallies[index] = count;
    }
    workgroupBarrier();
    var running = vec4<u32>(0u, 0u, 0u, 0u);
    for (var chunk = 0u; chunk < blocks; chunk = chunk + TILE) {
        scan[lane] = vec4<u32>(0u, 0u, 0u, 0u);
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
        atomicStore(&counters.counts[OPAQUE], running.x);
        atomicStore(&counters.counts[LAYER], running.y);
        atomicStore(&counters.counts[PICK], running.z);
        atomicStore(&counters.counts[SHADOW], running.w);
    }
}

@compute @workgroup_size(256)
fn mesh_compact(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    let lane = id.x;
    let total = arrayLength(&objects);
    let first = group.x * TILE;
    let object = first + lane;
    var flag = vec4<u32>(0u, 0u, 0u, 0u);
    if (object < total) {
        flag = evaluate(object);
    }
    scan[lane] = flag;
    workgroupBarrier();
    tile_scan(lane);
    let base = tallies[group.x] + scan[lane] - flag;
    if (object < total) {
        if (flag.x != 0u) {
            publish(object, OPAQUE, base.x);
        }
        if (flag.y != 0u) {
            publish(object, LAYER, base.y);
        }
        if (flag.z != 0u) {
            publish(object, PICK, base.z);
        }
        if (flag.w != 0u) {
            publish(object, SHADOW, base.w);
        }
    }
}
