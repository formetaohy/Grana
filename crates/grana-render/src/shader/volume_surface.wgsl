@group(1) @binding(2) var volume_depth: texture_2d<f32>;

fn volume_texel(pixel: vec2<i32>) -> vec2<i32> {
    let extent = vec2<i32>(textureDimensions(volume_depth));
    return clamp(pixel, vec2<i32>(0), extent - vec2<i32>(1));
}

fn volume_surface_at(pixel: vec2<i32>) -> Surface {
    let depth = textureLoad(volume_depth, volume_texel(pixel), 0).r;
    if (depth >= UNREACHED_DEPTH) {
        return empty_surface();
    }
    return Surface(depth, vec3<f32>(0.0), true);
}

fn volume_motion_at(pixel: vec2<i32>) -> Surface {
    return volume_surface_at(pixel);
}
