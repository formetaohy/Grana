// VARIANT v-skeleton: verbatim reduction of production probe 982.
// No break/continue inside the scan loops at all; the loop body is the
// simplest uniform-array read accumulation. Everything else identical.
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
        var touched = 0u;
        for (var rank = ideal; rank < count; rank += 1u) {
            let probe_field = level_field(rank);
            touched = touched + probe_field.grid.w;
        }
        for (var rank = ideal; rank > 0u; rank -= 1u) {
            let probe_field = level_field(rank - 1u);
            touched = touched + probe_field.grid.w;
        }
        sink[serial] = touched + u32(measure * 0.0);
    }
}
