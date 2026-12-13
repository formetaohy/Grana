// VARIANT v6-strict: maximally faithful strip of the crashing production path.
// Differences vs v5:
//   * level_measure itself reads the uniform array per-rank in its own small
//     loop (production did exactly this before the scan), so `ideal` depends
//     on an array scan outcome, not just arithmetic;
//   * sampled_count uses the actual hit index for the atomic (production did
//     atomicAdd(&brick_samples[hit]) — a divergent, data-dependent atomic);
//   * walk_open is invoked with a re-measured rank at every walk boundary, and
//     the scan result decides the walk exit — the production feedback loop.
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

fn level_violation(rank: u32, need: f32) -> f32 {
    let dims = level_field(rank).dims.xyz;
    let ratio = dims.x / 1024.0;
    return max(need * ratio, 1.0e-9);
}

fn level_measure(serial: u32, cursor: f32) -> f32 {
    var need = frame.measure.x - frame.measure.y * f32(serial % 3u) + cursor * 1.0e-4;
    need = max(need, 0.0);
    let count = window_count();
    var measure = f32(count - 1u);
    var decided = false;
    for (var rank = 0u; rank + 1u < count; rank += 1u) {
        let fine = level_violation(rank, 1.0 + need);
        let coarse = level_violation(rank + 1u, 1.0 + need);
        let hit = coarse < 1.0;
        let interpolates = fine > 1.0 && coarse < fine;
        let value = select(f32(rank), f32(rank) + log(fine) / log(fine / coarse), interpolates);
        if (!decided) {
            measure = select(f32(rank + 1u), value, hit);
            decided = hit;
        }
    }
    return max(measure, 0.0);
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
        atomicAdd(&sink[min(hit & 4095u, 4095u)], 1u);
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
    exit: f32,
    stride: f32,
    kind: u32,
    spot: Spot,
}

var<private> lane_state: array<vec4<f32>, 16>;

fn reset_lanes() {
    for (var channel = 0u; channel < 16u; channel += 1u) {
        lane_state[channel] = vec4<f32>(0.0);
    }
}

fn lanes_shaded() -> bool {
    var shaded = true;
    for (var channel = 0u; channel < 16u; channel += 1u) {
        shaded = shaded && lane_state[channel].a > 0.0;
    }
    return shaded;
}

fn walk_open(serial: u32, begin: f32, finish: f32) -> Walk {
    let voxel = vec3<f32>(f32(serial % 7u), f32(serial % 5u), f32(serial % 3u)) + vec3<f32>(begin);
    let measure = level_measure(serial, begin);
    let count = window_count();
    let coin = f32(hp_mix(serial ^ u32(begin * 1024.0)) % 1024u) / 1024.0;
    let rank = min(u32(floor(measure + coin * 0.5)), count - 1u);
    let spot = scan_spot(voxel, rank);
    let stride = 0.5 + f32(spot.hit & 3u) * 0.25;
    return Walk(min(begin + stride * 8.0, finish), stride, spot.kind, spot);
}

fn march(serial: u32) -> u32 {
    reset_lanes();
    var cursor = 0.0;
    let finish = 6.0 + f32(serial % 5u);
    var samples = 0u;
    var walked = walk_open(serial, cursor, finish);
    var held = 0xffffffffu;
    var live = cursor < finish;
    for (var iteration = 0u; iteration < 48u; iteration += 1u) {  // hard cap, as production
        if (live) {
            if (cursor >= walked.exit) {
                walked = walk_open(serial, cursor, finish);
                held = 0xffffffffu;
            } else if (walked.kind != SPOT_DATA) {
                cursor = walked.exit;
            } else {
                let voxel = vec3<f32>(cursor, cursor * 0.5, f32(serial % 3u));
                let local = voxel * walked.spot.scale + walked.spot.shift;
                let cell = u32(local.x) + 64u * (u32(local.y) + 64u * u32(local.z));
                if (cell != held) {
                    held = cell;
                    lane_state[1].a = lane_state[1].a + f32(cell & 1u);
                }
                lane_state[0] = lane_state[0] + vec4<f32>(local.x * 1.0e-6, 0.0, 0.0, 0.001);
                cursor = cursor + max(walked.stride, 0.25);
                samples += 1u;
            }
            live = cursor < finish
                && samples < 200u
                && !lanes_shaded();
        }
    }
    return samples + u32(lane_state[0].x) + u32(walked.spot.hit & 1u);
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
