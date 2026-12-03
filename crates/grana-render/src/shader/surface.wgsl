@group(1) @binding(0) var scene_surface: texture_2d<f32>;

fn surface_texel(at: vec2<i32>) -> vec2<i32> {
    let extent = vec2<i32>(textureDimensions(scene_surface));
    return clamp(at, vec2<i32>(0), extent - vec2<i32>(1));
}

fn surface_of(record: vec4<f32>) -> Surface {
    if (record.z >= UNREACHED_DEPTH) {
        return empty_surface();
    }
    if (record.w < NORMAL_REACH) {
        return Surface(record.z, vec3<f32>(0.0), true);
    }
    return Surface(record.z, octahedral_decode(record.xy), true);
}

fn surface_at(at: vec2<i32>) -> Surface {
    return surface_of(textureLoad(scene_surface, surface_texel(at), 0));
}

fn surface_depth(at: vec2<i32>) -> f32 {
    return textureLoad(scene_surface, surface_texel(at), 0).z;
}

fn surface_share_of_volume(record: vec4<f32>) -> f32 {
    return f32(record.w < SURFACE_OBJECT);
}
