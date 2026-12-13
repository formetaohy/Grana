// VARIANT v5-verbatim: domain-stripped but control-flow-VERBATIM mirror of
// the actual pre-fix production scan (git 5ed5ec87~1, volume_spot):
//
//   fn scan_spot(voxel: vec3<f32>, floor: u32) -> Spot {
//       let count = window_count();
//       let ideal = min(floor, count - 1u);
//       for (var rank = ideal; rank < count; rank += 1u) {    <- runtime uniform bound
//           let spot = spot_data(rank, voxel);
//           if (spot.kind != SPOT_NONE) {
//               sampled_count(spot.hit);                       <- atomic inside the loop
//               return spot;                                   <- RETURN out of the function
//           }
//       }
//       for (var rank = ideal; rank > 0u; rank -= 1u) {       <- runtime uniform start
//           let spot = spot_data(rank - 1u, voxel);
//           if (spot.kind != SPOT_NONE) {
//               sampled_count(spot.hit);
//               return spot;
//           }
//       }
//       return spot_data(0u, voxel);
//   }
//
// spot_data mirrors production control flow exactly: uniform array element
// copied by value, early return, chained uniform->storage index, kind selects.
// IMPORTANT DIFFERENCE vs earlier variants: the loop exits with `return`,
// not `break` — the exact shape that crashed in production.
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
@group(0) @binding(2) var<storage, read_write> sink: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read> table: array<u32>;

fn window_count() -> u32 {
    return frame.window.x;
}

fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}

fn level_measure(serial: u32, cursor: f32) -> f32 {
    return frame.measure.x - frame.measure.y * f32(serial % 3u) + cursor * 1.0e-4;
}

fn hp_mix(input: u32) -> u32 {
    var value = input;
    value ^= value >> 16u;
    value *= 0x21f0aaadu;
    value ^= value >> 15u;
    value *= 0xd35a2d97u;
    value ^= value >> 15u;
    return value ^ 0xe6fe3bebu;
}

const NO_SLOT: u32 = 0xffffffffu;
const SPOT_NONE: u32 = 0u;
const SPOT_EMPTY: u32 = 1u;
const SPOT_DATA: u32 = 2u;

struct Spot {
    kind: u32,
    hit: u32,
    scale: vec3<f32>,
    shift: vec3<f32>,
}

fn spot_data(rank: u32, voxel: vec3<f32>) -> Spot {
    let field = level_field(rank);
    let position = voxel * field.scale.xyz + field.shift.xyz;
    if (any(position < vec3<f32>(0.0)) || any(position >= field.dims.xyz)) {
        return Spot(SPOT_NONE, field.grid.w, field.scale.xyz, field.shift.xyz);
    }
    let cell = u32(position.x) + 64u * (u32(position.y) + 64u * u32(position.z));
    let record_index = field.grid.w + (cell % max(field.span.y, 1u));
    let record = table[min(record_index, arrayLength(&table) - 1u)];
    let slot = record & 0xffffu;
    if (slot != 0u) {
        return Spot(SPOT_DATA, record_index, field.scale.xyz, field.shift.xyz);
    }
    if ((record & 0x10000u) != 0u) {
        return Spot(SPOT_EMPTY, record_index, field.scale.xyz, field.shift.xyz);
    }
    return Spot(SPOT_NONE, record_index, field.scale.xyz, field.shift.xyz);
}

fn sampled_count(hit: u32) {
    if (frame.window.z != 0u) {
        atomicAdd(&sink[min(hit, 4095u)], 0u);
    }
}

fn scan_spot(voxel: vec3<f32>, floor: u32) -> Spot {
    let count = window_count();
    let ideal = min(floor, count - 1u);
    for (var rank = ideal; rank < count; rank += 1u) {  // runtime uniform bound
        let spot = spot_data(rank, voxel);
        if (spot.kind != SPOT_NONE) {
            sampled_count(spot.hit);
            return spot;
        }
    }
    for (var rank = ideal; rank > 0u; rank -= 1u) {  // runtime uniform start
        let spot = spot_data(rank - 1u, voxel);
        if (spot.kind != SPOT_NONE) {
            sampled_count(spot.hit);
            return spot;
        }
    }
    return spot_data(0u, voxel);
}

struct Walk {
    cursor: f32,
    exit: f32,
    stride: f32,
    kind: u32,
}

var<private> lane_state: array<vec4<f32>, 4>;

fn reset_lanes() {
    for (var channel = 0u; channel < 4u; channel += 1u) {
        lane_state[channel] = vec4<f32>(0.0);
    }
}

fn lanes_shaded() -> bool {
    var shaded = true;
    for (var channel = 0u; channel < 4u; channel += 1u) {
        shaded = shaded && lane_state[channel].a > 0.0;
    }
    return shaded;
}

fn walk_open(serial: u32, begin: f32, finish: f32) -> Walk {
    let voxel = vec3<f32>(f32(serial % 7u), f32(serial % 5u), f32(serial % 3u)) + vec3<f32>(begin);
    let measure = max(level_measure(serial, begin), 0.0);
    let count = window_count();
    let coin = f32(hp_mix(serial) % 1024u) / 1024.0;
    let rank = min(u32(floor(measure + coin * 0.5)), count - 1u);
    let spot = scan_spot(voxel, rank);
    let stride = 0.5 + f32(spot.hit & 3u) * 0.25;
    return Walk(begin, min(begin + stride * 8.0, finish), stride, spot.kind);
}

fn march(serial: u32) -> u32 {
    reset_lanes();
    var cursor = 0.0;
    let finish = 6.0 + f32(serial % 5u);
    var samples = 0u;
    var walked = Walk(cursor, min(4.0, finish), 0.5, SPOT_DATA);
    var live = cursor < finish;
    for (var iteration = 0u; iteration < 48u; iteration += 1u) {  // hard cap, as production
        if (live) {
            if (cursor >= walked.exit) {
                walked = walk_open(serial, cursor, finish);
            } else {
                cursor = min(cursor + max(walked.stride, 0.25), walked.exit);
                let voxel = vec3<f32>(cursor, cursor * 0.5, f32(serial % 3u));
                lane_state[0] = lane_state[0] + vec4<f32>(voxel.x * 1.0e-6, 0.0, 0.0, 0.0);
                samples += 1u;
            }
            cursor = cursor + max(walked.stride, 0.25);
            live = cursor < finish
                && samples < 200u
                && !lanes_shaded();
        }
    }
    return samples + u32(lane_state[0].x);
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * 64u;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        atomicStore(&sink[serial], march(serial));
    }
}
