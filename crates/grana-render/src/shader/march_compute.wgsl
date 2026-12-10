@group(6) @binding(0) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(6) @binding(1) var<storage, read> wavefront_pixels: array<u32>;
@group(6) @binding(2) var<storage, read> wavefront_control: Control;
@group(6) @binding(3) var volume_write: texture_storage_2d<r32float, write>;
@group(6) @binding(4) var<storage, read_write> march_states: array<MarchState>;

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
    for (var serial = id.x; serial < wavefront_control.count; serial = serial + stride) {
        let slot = wavefront_pixels[serial];
        var state = march_states[slot];
        if ((state.flags & MARCH_DONE) != 0u) {
            continue;
        }
        let pixel = wavefront_pixel(slot);
        if ((state.flags & MARCH_STARTED) == 0u) {
            reset_lanes();
        } else {
            load_lanes(pixel);
        }
        let ndc = jittered(pixel, base_ndc(pixel));
        let resolution = resolve(pixel, ndc, frame.lens);
        let march = march_segment(pixel, resolution, sample_phase(pixel), &state);
        march_states[slot] = state;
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
