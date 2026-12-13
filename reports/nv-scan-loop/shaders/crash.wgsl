// CRASH VARIANT
// Runtime-uniform-bounded two-way scan loops. Identical to control.wgsl except
// for the loop bounds marked with BOUNDARY comments. On the affected NVIDIA
// driver this shader never terminates its scan loops and kills the device.
//
// Layout of the ScanParams uniform, written by the host byte-exactly:
//   levels  array<LevelField, 8>  @ offset   0, stride 80 -> 640 bytes
//   window  vec4<u32>             @ offset 640   (.x = window count, .z = gate)
//   lane    vec4<u32>             @ offset 656
//   measure vec4<f32>             @ offset 672   (.x = base, .y = stride scale)
//   total 688 bytes

const LEVEL_LIMIT: u32 = 8u;

struct LevelField {
    scale: vec4<f32>,
    shift: vec4<f32>,
    grid: vec4<u32>,
    dims: vec4<f32>,
    span: vec4<u32>,
}

struct ScanParams {
    levels: array<LevelField, LEVEL_LIMIT>,
    window: vec4<u32>,
    lane: vec4<u32>,
    measure: vec4<f32>,
}

struct Control {
    x: u32,
    y: u32,
    z: u32,
    count: u32,
}

@group(0) @binding(0) var<uniform> frame: ScanParams;
@group(0) @binding(1) var<storage, read> control: Control;
@group(0) @binding(2) var<storage, read_write> sink: array<u32>;

fn window_count() -> u32 {
    return frame.window.x;
}

fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}

fn level_measure(serial: u32) -> f32 {
    return frame.measure.x - frame.measure.y * f32(serial % 3u);
}

fn probe_level(rank: u32, voxel: vec3<f32>) -> u32 {
    let field = level_field(rank);
    if (any(voxel < vec3<f32>(0.0)) || any(voxel >= field.dims.xyz)) {
        return field.grid.w;
    }
    return field.grid.w + field.span.x + u32(field.scale.x);
}

fn scan(voxel: vec3<f32>, floor: u32) -> u32 {
    let count = window_count();
    let ideal = min(floor, count - 1u);
    var touched = probe_level(ideal, voxel);
    var found = (touched & 1u) != 0u;
    for (var rank = ideal; rank < count; rank += 1u) {  // BOUNDARY: runtime uniform bound
        if (found) {
            break;
        }
        let candidate = probe_level(rank, voxel);
        if ((candidate & 1u) != 0u) {
            touched = touched + candidate;
            found = true;
        } else if ((candidate & 2u) != 0u) {
            touched = touched + candidate + 2u;
            continue;
        } else {
            touched = touched + candidate;
        }
    }
    for (var rank = ideal; rank > 0u; rank -= 1u) {  // BOUNDARY: runtime uniform start
        if (found) {
            break;
        }
        let candidate = probe_level(rank - 1u, voxel);
        if ((candidate & 1u) != 0u) {
            touched = touched + candidate;
            found = true;
        } else if ((candidate & 2u) != 0u) {
            touched = touched + candidate + 2u;
            continue;
        } else {
            touched = touched + candidate;
        }
    }
    if (!found) {
        touched = touched + probe_level(0u, voxel);
    }
    return touched;
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * 64u;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let measure = max(level_measure(serial), 0.0);
        let count = window_count();
        let ideal = min(u32(floor(measure)), count - 1u);
        let voxel = vec3<f32>(f32(serial % 7u), f32(serial % 5u), f32(serial % 3u));
        let touched = scan(voxel, ideal);
        sink[serial] = touched + u32(measure * 0.0);
    }
}
