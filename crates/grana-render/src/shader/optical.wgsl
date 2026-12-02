const OPTICAL_MINIMUM_TAU: f32 = 1.0e-8;

const LABEL_EXTINCTION: f32 = 0.65;

struct IsoHit {
    found: bool,
    channel: u32,
}

struct Optical {
    emission: vec3<f32>,
    extinction: f32,
    gradient: vec3<f32>,
    peak: bool,
    iso: IsoHit,
}

struct ChannelSample {
    emission: vec3<f32>,
    extinction: f32,
}

struct Field {
    value: f32,
    gradient: vec3<f32>,
    presence: f32,
    label: f32,
}

fn no_iso_hit() -> IsoHit {
    return IsoHit(false, 0u);
}

fn iso_threshold(channel: u32) -> f32 {
    return select(0.5, channel_threshold(channel), !channel_categorical(channel));
}

fn iso_position(field: Field, channel: u32) -> f32 {
    return select(field.value, field.value / max(field.presence, 1.0e-6), channel_categorical(channel));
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

fn channel_optical(channel: u32, value: f32) -> ChannelSample {
    let opacity = channel_opacity(channel);
    if (channel_empty(channel, value)) {
        return ChannelSample(vec3<f32>(0.0), 0.0);
    }
    let extinction = channel_tau(channel, value);
    let weight = extinction.a * opacity;
    return ChannelSample(extinction.rgb * weight, weight);
}

fn label_colour(channel: u32, label: f32) -> vec3<f32> {
    var color = channel_tau(channel, label).rgb;
    if (label_selected(channel, label) > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn channel_extinction(channel: u32, value: f32) -> f32 {
    if (channel_maximum(channel)) {
        return 0.0;
    }
    let opacity = channel_opacity(channel);
    if (channel_categorical(channel)) {
        let weight = label_alpha(channel, value) * opacity;
        if (weight <= 0.0) {
            return 0.0;
        }
        let sigma = select(LABEL_EXTINCTION, ISO_EXTINCTION, channel_isosurface(channel));
        return sigma * weight;
    }
    if (channel_isosurface(channel)) {
        return iso_density(channel, value) * opacity;
    }
    return channel_tau(channel, value).a * opacity;
}

fn corner_field(spot: Spot, pack: u32, channel: u32, component: u32, weight: vec3<f32>) -> Field {
    let base = clamp(
        vec3<i32>(floor(weight)),
        vec3<i32>(-1),
        vec3<i32>(i32(BRICK_SIDE) - 1),
    );
    let fraction = clamp(weight - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(spot.tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    let categorical = channel_categorical(channel);
    var corner: array<f32, 8>;
    var label = 0.0;
    var presence = -1.0;
    for (var index = 0u; index < 8u; index += 1u) {
        let offset = vec3<u32>(index & 1u, (index >> 1u) & 1u, (index >> 2u) & 1u);
        let held = textureLoad(atlases[pack], low + offset, 0)[component];
        if (!categorical) {
            corner[index] = held;
            continue;
        }
        let alpha = label_alpha(channel, held);
        if (alpha > presence) {
            presence = alpha;
            label = held;
        }
        corner[index] = alpha;
    }
    let near = mix(
        mix(corner[0], corner[1], fraction.x),
        mix(corner[2], corner[3], fraction.x),
        fraction.y,
    );
    let far = mix(
        mix(corner[4], corner[5], fraction.x),
        mix(corner[6], corner[7], fraction.x),
        fraction.y,
    );
    let dx = mix(
        mix(corner[1] - corner[0], corner[3] - corner[2], fraction.y),
        mix(corner[5] - corner[4], corner[7] - corner[6], fraction.y),
        fraction.z,
    );
    let dy = mix(
        mix(corner[2] - corner[0], corner[3] - corner[1], fraction.x),
        mix(corner[6] - corner[4], corner[7] - corner[5], fraction.x),
        fraction.z,
    );
    return Field(
        mix(near, far, fraction.z),
        vec3<f32>(dx, dy, far - near),
        max(presence, 0.0),
        label,
    );
}

fn spot_field(spot: Spot, local: vec3<f32>, channel: u32) -> Field {
    return corner_field(
        spot,
        channel / PACK,
        channel,
        channel % PACK,
        local - vec3<f32>(0.5),
    );
}

fn sample_pack(
    pack: u32,
    spot: Spot,
    local: vec3<f32>,
    has_prev: bool,
    emission: ptr<function, vec3<f32>>,
    extinction: ptr<function, f32>,
    gradient: ptr<function, vec3<f32>>,
    peaks: ptr<function, array<vec4<f32>, CHANNEL_LIMIT>>,
    prev_iso: ptr<function, array<f32, CHANNEL_LIMIT>>,
    iso: ptr<function, IsoHit>,
    grown: ptr<function, bool>,
) {
    let offset = local - vec3<f32>(0.5);
    for (var component = 0u; component < PACK; component += 1u) {
        let channel = pack * PACK + component;
        if (!channel_active(channel)) {
            continue;
        }
        let field = corner_field(spot, pack, channel, component, offset);
        if (channel_isosurface(channel)) {
            let threshold = iso_threshold(channel);
            let position = iso_position(field, channel);
            let previous = (*prev_iso)[channel];
            (*prev_iso)[channel] = position;
            if (position >= threshold && (!has_prev || previous < threshold) && !(*iso).found) {
                (*iso).found = true;
                (*iso).channel = channel;
            }
            continue;
        }
        if (channel_categorical(channel)) {
            if (field.value <= 0.0) {
                continue;
            }
            let albedo = label_colour(channel, field.label);
            let opacity = channel_opacity(channel);
            if (channel_peak(channel)) {
                let weight = field.value * opacity;
                if (weight > (*peaks)[channel].a) {
                    (*peaks)[channel] = vec4<f32>(albedo, weight);
                    *grown = true;
                }
            } else {
                let density = LABEL_EXTINCTION * field.value * opacity;
                *emission += albedo * density;
                *extinction += density;
            }
            *gradient += field.gradient;
            continue;
        }
        if (channel_peak(channel)) {
            if (!channel_empty(channel, field.value) && field.value > (*peaks)[channel].x) {
                (*peaks)[channel] = vec4<f32>(field.value, 0.0, 0.0, 1.0);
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
    has_prev: bool,
    peaks: ptr<function, array<vec4<f32>, CHANNEL_LIMIT>>,
    prev_iso: ptr<function, array<f32, CHANNEL_LIMIT>>,
) -> Optical {
    let local = spot_local(spot, voxel);
    var extinction = 0.0;
    var emission = vec3<f32>(0.0);
    var gradient = vec3<f32>(0.0);
    var iso = no_iso_hit();
    var grown = false;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
            continue;
        }
        sample_pack(
            pack,
            spot,
            local,
            has_prev,
            &emission,
            &extinction,
            &gradient,
            peaks,
            prev_iso,
            &iso,
            &grown,
        );
    }
    return Optical(emission, extinction, gradient, grown, iso);
}