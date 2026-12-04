const OPTICAL_MINIMUM_TAU: f32 = 1.0e-8;

const LABEL_EXTINCTION: f32 = 0.65;

struct ChannelSample {
    emission: vec3<f32>,
    extinction: f32,
}

struct Optical {
    emission: vec3<f32>,
    extinction: f32,
    gradient: vec3<f32>,
    peak: bool,
}

struct Field {
    value: f32,
    gradient: vec3<f32>,
}

fn iso_density(channel: u32, value: f32) -> f32 {
    let inverse = channels[channel].inverse;
    if (inverse <= 0.0) {
        return 0.0;
    }
    let softness = ISO_SOFTNESS / inverse;
    let threshold = channel_threshold(channel);
    return ISO_EXTINCTION * smoothstep(threshold - softness, threshold + softness, value);
}

fn label_colour(channel: u32, label: f32) -> vec3<f32> {
    var color = channel_tau(channel, label).rgb;
    if (label_selected(channel, label) > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn channel_optical(channel: u32, value: f32) -> ChannelSample {
    let opacity = channel_opacity(channel);
    if (channel_empty(channel, value)) {
        return ChannelSample(vec3<f32>(0.0), 0.0);
    }
    let extinction = channel_tau(channel, value);
    let weight = extinction.a * opacity;
    return ChannelSample(extinction.rgb * weight, weight);
}

fn channel_extinction(channel: u32, value: f32) -> f32 {
    if (channel_maximum(channel)) {
        return 0.0;
    }
    let opacity = channel_opacity(channel);
    if (channel_categorical(channel)) {
        let weight = label_alpha(channel, value) * opacity;
        return LABEL_EXTINCTION * weight;
    }
    if (channel_isosurface(channel)) {
        return iso_density(channel, value) * opacity;
    }
    return channel_tau(channel, value).a * opacity;
}

fn corner_field(
    near: vec4<f32>,
    across: vec4<f32>,
    down: vec4<f32>,
    corner: vec4<f32>,
    far: vec4<f32>,
    far_across: vec4<f32>,
    far_down: vec4<f32>,
    far_corner: vec4<f32>,
    component: u32,
    weight: vec3<f32>,
) -> Field {
    let front = mix(
        mix(near[component], across[component], weight.x),
        mix(down[component], corner[component], weight.x),
        weight.y,
    );
    let back = mix(
        mix(far[component], far_across[component], weight.x),
        mix(far_down[component], far_corner[component], weight.x),
        weight.y,
    );
    let dx = mix(
        mix(across[component] - near[component], corner[component] - down[component], weight.y),
        mix(
            far_across[component] - far[component],
            far_corner[component] - far_down[component],
            weight.y,
        ),
        weight.z,
    );
    let dy = mix(
        mix(down[component] - near[component], corner[component] - across[component], weight.x),
        mix(
            far_down[component] - far[component],
            far_corner[component] - far_across[component],
            weight.x,
        ),
        weight.z,
    );
    return Field(mix(front, back, weight.z), vec3<f32>(dx, dy, back - front));
}

fn sample_pack(
    pack: u32,
    spot: Spot,
    local: vec3<f32>,
    emission: ptr<function, vec3<f32>>,
    extinction: ptr<function, f32>,
    gradient: ptr<function, vec3<f32>>,
    peaks: ptr<function, array<f32, CHANNEL_LIMIT>>,
    grown: ptr<function, bool>,
) {
    let point = local - vec3<f32>(0.5);
    let base = clamp(
        vec3<i32>(floor(point)),
        vec3<i32>(-1),
        vec3<i32>(i32(BRICK_SIDE) - 1),
    );
    let weight = clamp(point - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(spot.tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    let near = textureLoad(atlases[pack], low, 0);
    let across = textureLoad(atlases[pack], low + vec3<u32>(1u, 0u, 0u), 0);
    let down = textureLoad(atlases[pack], low + vec3<u32>(0u, 1u, 0u), 0);
    let corner = textureLoad(atlases[pack], low + vec3<u32>(1u, 1u, 0u), 0);
    let far = textureLoad(atlases[pack], low + vec3<u32>(0u, 0u, 1u), 0);
    let far_across = textureLoad(atlases[pack], low + vec3<u32>(1u, 0u, 1u), 0);
    let far_down = textureLoad(atlases[pack], low + vec3<u32>(0u, 1u, 1u), 0);
    let far_corner = textureLoad(atlases[pack], low + vec3<u32>(1u, 1u, 1u), 0);
    for (var component = 0u; component < PACK; component += 1u) {
        let channel = pack * PACK + component;
        if (!channel_active(channel) || channel_solid(channel)) {
            continue;
        }
        let field = corner_field(
            near,
            across,
            down,
            corner,
            far,
            far_across,
            far_down,
            far_corner,
            component,
            weight,
        );
        if (MIP && channel_peak(channel)) {
            if (!channel_empty(channel, field.value) && field.value > (*peaks)[channel]) {
                (*peaks)[channel] = field.value;
                *grown = true;
            }
            continue;
        }
        let row = channel_optical(channel, field.value);
        *emission += row.emission;
        *extinction += row.extinction;
        *gradient += field.gradient;
    }
}

fn optical_sample(
    spot: Spot,
    voxel: vec3<f32>,
    peaks: ptr<function, array<f32, CHANNEL_LIMIT>>,
) -> Optical {
    let local = spot_local(spot, voxel);
    var extinction = 0.0;
    var emission = vec3<f32>(0.0);
    var gradient = vec3<f32>(0.0);
    var grown = false;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
            continue;
        }
        sample_pack(
            pack,
            spot,
            local,
            &emission,
            &extinction,
            &gradient,
            peaks,
            &grown,
        );
    }
    return Optical(emission, extinction, gradient, grown);
}
