@group(1) @binding(0) var volume_depth: texture_2d<f32>;

@group(5) @binding(0) var<storage, read> carried_peaks: array<u32>;

struct Slab {
    colour: vec3<f32>,
    opacity: f32,
    depth: f32,
}

fn volume_texel(at: vec2<i32>) -> vec2<i32> {
    let extent = vec2<i32>(textureDimensions(volume_depth));
    return clamp(at, vec2<i32>(0), extent - vec2<i32>(1));
}

fn pixel_peaks(at: vec2<i32>) -> array<f32, CHANNEL_LIMIT> {
    var peaks: array<f32, CHANNEL_LIMIT>;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        peaks[channel] = -1.0;
    }
    let lanes = peak_lane();
    let base = pixel_slot(at) * lanes;
    for (var channel = 0u; channel < lanes; channel += 1u) {
        peaks[channel] = peak_decode(carried_peaks[base + channel]);
    }
    return peaks;
}

fn resolve_slab(clip_position: vec4<f32>) -> Slab {
    let at = vec2<i32>(clip_position.xy);
    let projected = project_apply(pixel_peaks(at));
    return Slab(projected.rgb, projected.a, textureLoad(volume_depth, volume_texel(at), 0).r);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let slab = resolve_slab(input.clip_position);
    let layers = append_residual(gather_layers(input.clip_position), input.clip_position);
    var boundary = 0u;
    while (boundary < layers.count && layers.depth[boundary] < slab.depth) {
        boundary += 1u;
    }
    if (slab.depth >= 1.0) {
        boundary = 0u;
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    for (var index = layers.count; index > boundary; index -= 1u) {
        let layer = layer_color(layers.color[index - 1u]);
        radiance = layer.rgb + (1.0 - layer.a) * radiance;
        transmittance *= 1.0 - layer.a;
    }
    radiance = slab.colour + (1.0 - slab.opacity) * radiance;
    transmittance *= 1.0 - slab.opacity;
    for (var index = boundary; index > 0u; index -= 1u) {
        let layer = layer_color(layers.color[index - 1u]);
        radiance = layer.rgb + (1.0 - layer.a) * radiance;
        transmittance *= 1.0 - layer.a;
    }
    return vec4<f32>(radiance, 1.0 - transmittance);
}
