@group(6) @binding(0) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(6) @binding(1) var<storage, read> wavefront: array<u32>;
@group(6) @binding(2) var<storage, read> control: Control;
@group(6) @binding(3) var volume_write: texture_storage_2d<r32float, write>;

fn base_ndc(pixel: vec2<i32>) -> vec2<f32> {
    let local = (vec2<f32>(pixel) - frame.viewport.xy + vec2<f32>(0.5, 0.5)) / frame.viewport.zw;
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * MARCH_TILE;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let slot = wavefront_slot(serial);
        let pixel = wavefront_pixel(slot);
        reset_lanes();
        let ndc = jittered(pixel, base_ndc(pixel));
        let resolution = resolve(pixel, ndc, frame.lens);
        var state = MarchState(0.0, 0.0, 0.0, 0u, 0u, 0u, 0u, 0u);
        let march = march_volume(pixel, resolution, sample_phase(pixel), &state);
        if ((state.flags & MARCH_DONE) != 0u) {
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(march.depth, 0.0, 0.0, 0.0));
            if (march.proven) {
                atomicOr(&settle_states[slot], SETTLE_PROVEN);
            } else {
                atomicOr(&settle_states[slot], SETTLE_BLOCKED);
            }
        } else {
            store_raw_lanes(pixel);
        }
    }
}
