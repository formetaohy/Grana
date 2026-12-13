// VARIANT v3-context: escalation step 鈥?everything v2 had, plus:
//   * chained indexing: uniform value -> storage table read -> dependent use
//     inside the scan body (production read bricks[uniform-derived index]);
//   * an atomicAdd on a storage counter inside the scanned path (production
//     sampled_count did exactly that);
//   * per-thread hash decorrelation of the scanned rank (production used a
//     hashed coin to pick the starting rank).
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

fn probe_level(rank: u32, voxel: vec3<f32>) -> u32 {
    let field = level_field(rank);
    let position = voxel * field.scale.xyz + field.shift.xyz;
    if (any(position < vec3<f32>(0.0)) || any(position >= field.dims.xyz)) {
        return field.grid.w;
    }
    let cell = u32(position.x) + 64u * (u32(position.y) + 64u * u32(position.z));
    return field.grid.w + field.span.x + (cell & 1u);
}

const SPOT_NONE: u32 = 0u;
const SPOT_DATA: u32 = 2u;

struct Spot {
    kind: u32,
    hit: u32,
}

fn spot_data(rank: u32, voxel: vec3<f32>) -> Spot {
    let field = level_field(rank);
    let position = voxel * field.scale.xyz + field.shift.xyz;
    if (any(position < vec3<f32>(0.0)) || any(position >= field.dims.xyz)) {
        return Spot(SPOT_NONE, field.grid.w);
    }
    let cell = u32(position.x) + 64u * (u32(position.y) + 64u * u32(position.z));
    let record_index = field.grid.w + (cell % field.span.y);
    let record = table[min(record_index, arrayLength(&table) - 1u)];
    if ((record & 3u) == 3u) {
        return Spot(SPOT_NONE, record_index);
    }
    return Spot(SPOT_DATA, record + field.span.x);
}

fn scan_spot(voxel: vec3<f32>, floor: u32) -> Spot {
    let count = window_count();
    let ideal = min(floor, count - 1u);
    var spot = spot_data(ideal, voxel);
    for (var rank = ideal; rank < count; rank += 1u) {  // runtime uniform bound
        if (spot.kind != SPOT_NONE) {
            break;
        }
        let candidate = spot_data(rank, voxel);
        if (candidate.kind != SPOT_NONE) {
            spot = candidate;
            break;
        }
    }
    for (var rank = ideal; rank > 0u; rank -= 1u) {  // runtime uniform start
        if (spot.kind != SPOT_NONE) {
            break;
        }
        let candidate = spot_data(rank - 1u, voxel);
        if (candidate.kind != SPOT_NONE) {
            spot = candidate;
            break;
        }
    }
    if (spot.kind == SPOT_NONE) {
        return spot_data(0u, voxel);
    }
    if (frame.window.z != 0u) {
        atomicAdd(&sink[4095u], 0u);
    }
    return spot;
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
                let voxel = vec3<f32>(cursor, cursor * 0.5, f32(serial % 3u));
                let count = window_count();
                let ideal = min(u32(floor(max(level_measure(serial, cursor), 0.0))), count - 1u);
                var touched = 0u;
                var found = false;
                for (var rank = ideal; rank < count; rank += 1u) {  // runtime uniform bound
                    if (found) {
                        break;
                    }
                    let candidate = probe_level(rank, voxel);
                    if ((candidate & 1u) != 0u) {
                        touched = touched + candidate;
                        found = true;
                    } else {
                        touched = touched + candidate;
                        continue;
                    }
                }
                for (var rank = ideal; rank > 0u; rank -= 1u) {  // runtime uniform start
                    if (found) {
                        break;
                    }
                    let candidate = probe_level(rank - 1u, voxel);
                    if ((candidate & 1u) != 0u) {
                        touched = touched + candidate;
                        found = true;
                    } else {
                        touched = touched + candidate;
                        continue;
                    }
                }
                lane_state[0] = lane_state[0] + vec4<f32>(f32(touched & 255u) * 1.0e-6, 0.0, 0.0, 0.0);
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
