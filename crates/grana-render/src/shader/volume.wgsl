@group(1) @binding(0) var volume_depth: texture_2d<f32>;

@group(5) @binding(0) var<storage, read> carried_peaks: array<u32>;

@group(6) @binding(0) var<storage, read> label_records: array<LabelHeld>;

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

fn pixel_labels(at: vec2<i32>) -> vec4<f32> {
    let lanes = label_lane();
    if (lanes == 0u) {
        return vec4<f32>(0.0);
    }
    let base = pixel_slot(at) * lanes;
    var colour = vec4<f32>(0.0);
    for (var lane = 0u; lane < lanes; lane += 1u) {
        let record = label_records[base + lane];
        if (record.near == LABEL_NEAR_NONE) {
            continue;
        }
        let held = label_unpack(record.rg, record.ba);
        colour = held + (1.0 - held.a) * colour;
    }
    return colour;
}

fn pixel_label_depth(at: vec2<i32>) -> f32 {
    let lanes = label_lane();
    if (lanes == 0u) {
        return 1.0;
    }
    let base = pixel_slot(at) * lanes;
    var depth = 1.0;
    for (var lane = 0u; lane < lanes; lane += 1u) {
        let held = label_near_decode(label_records[base + lane].near);
        depth = min(depth, held);
    }
    return depth;
}

fn resolve_slab(clip_position: vec4<f32>) -> Slab {
    let at = vec2<i32>(clip_position.xy);
    let projected = project_apply(pixel_peaks(at));
    let labels = pixel_labels(at);
    let depth = min(textureLoad(volume_depth, volume_texel(at), 0).r, pixel_label_depth(at));
    let colour = labels.rgb + (1.0 - labels.a) * projected.rgb;
    let opacity = labels.a + (1.0 - labels.a) * projected.a;
    return Slab(colour, opacity, depth);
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
