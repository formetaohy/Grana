@group(5) @binding(0) var volume_depth_write: texture_storage_2d<r32float, write>;

@group(5) @binding(1) var volume_colour_write: texture_storage_2d<rgba16float, write>;

fn base_ndc(pixel: vec2<i32>) -> vec2<f32> {
    let local = (vec2<f32>(pixel) - frame.viewport.xy + vec2<f32>(0.5, 0.5)) / frame.viewport.zw;
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}

@compute @workgroup_size(8, 8)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let extent = vec2<u32>(u32(frame.viewport.z + 0.5), u32(frame.viewport.w + 0.5));
    if (id.x >= extent.x || id.y >= extent.y) {
        return;
    }
    let pixel = vec2<i32>(frame.viewport.xy) + vec2<i32>(id.xy);
    let ndc = jittered(pixel, base_ndc(pixel));
    let resolution = resolve(pixel, ndc, frame.lens);
    reset_lanes();
    let march = march_volume(pixel, resolution, sample_phase_at(frame.tag.y, pixel));
    let slab = compose_lanes();
    textureStore(volume_depth_write, pixel, vec4<f32>(march.depth, 0.0, 0.0, 0.0));
    textureStore(volume_colour_write, pixel, slab);
}
