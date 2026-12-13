// VARIANT v7-synth: hand-synthesized minimal carrier of the crash topology
// proven by bisection over the production module:
//   (1) a runtime-uniform-bounded loop whose result feeds
//   (2) `ideal = min(u32(floor(measure)), count - 1u)`, which seeds
//   (3) a descending scan `for (var rank = ideal; rank > 0u; rank -= 1u)`
// All bounds come from the same uniform load. No textures, no arrays inside
// the loops, no marching state.
const LEVEL_LIMIT: u32 = 8u;

struct LevelField {
    scale: vec4<f32>,
    shift: vec4<f32>,
    grid: vec4<u32>,
    dims: vec4<f32>,
    span: vec4<u32>,
}

struct ScanParams {
    view_projection: mat4x4<f32>,
    inv_view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    region_center: vec4<f32>,
    region_axis: array<vec4<f32>, 3>,
    atlas: vec4<u32>,
    shading: vec4<f32>,
    march: vec4<f32>,
    viewport: vec4<f32>,
    jitter: vec4<f32>,
    planes: array<vec4<f32>, 6>,
    light_view: mat4x4<f32>,
    light_inverse: mat4x4<f32>,
    light_reach: vec4<f32>,
    oit: vec4<u32>,
    clip: vec4<f32>,
    tag: vec4<u32>,
    dims: vec4<f32>,
    origin: vec4<f32>,
    axes: array<vec4<f32>, 3>,
    inverses: array<vec4<f32>, 3>,
    projection: vec4<f32>,
    lens: vec4<f32>,
    sampling: vec4<f32>,
    slice: vec4<f32>,
    slice_view: vec4<f32>,
    occupancy: vec4<f32>,
    bounds: vec4<u32>,
    packs: vec4<u32>,
    levels: array<LevelField, LEVEL_LIMIT>,
    window: vec4<u32>,
    lane: vec4<u32>,
    measure: vec4<f32>,
    settle: vec4<f32>,
    flags: vec4<f32>,
    pack_channels: array<vec4<u32>, 16>,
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
@group(0) @binding(3) var<storage, read> table: array<u32>;

fn window_count() -> u32 {
    return frame.window.x;
}

fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}

fn level_measure(serial: u32) -> f32 {
    var need = vec3<f32>(
        frame.measure.x - frame.measure.y * f32(serial % 3u),
        frame.measure.x,
        frame.measure.x,
    );
    let count = window_count();
    var measure = f32(count - 1u);
    var decided = false;
    for (var rank = 0u; rank + 1u < count; rank += 1u) {
        let fine = level_field(rank).dims.x / 1024.0;
        let coarse = level_field(rank + 1u).dims.x / 1024.0;
        let hit = coarse < need.x;
        let interpolates = fine > need.x && coarse < fine;
        let value = select(f32(rank), f32(rank) + log(fine) / log(fine / coarse), interpolates);
        if (!decided) {
            measure = select(f32(rank + 1u), value, hit);
            decided = hit;
        }
    }
    need.z = measure;
    return max(measure, 0.0);
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * 64u;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let measure = level_measure(serial) - frame.measure.y * f32(serial % 3u) * 2.0;
        let count = window_count();
        let ideal = min(u32(floor(measure)), count - 1u);
        var touched = 0u;
        for (var rank = ideal; rank < count; rank += 1u) {
            touched = touched + rank + count;
        }
        for (var rank = ideal; rank > 0u; rank -= 1u) {
            touched = touched + rank + count;
        }
        sink[serial] = touched + table[serial % 4096u] * 0u;
    }
}
