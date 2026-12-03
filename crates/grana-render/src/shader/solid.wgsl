const SOLID_EXTINCTION: f32 = 8.0;
const SOLID_SHELL: f32 = 0.5;

struct SolidHit {
    found: bool,
    channel: u32,
    label: f32,
    value: f32,
    gradient: vec3<f32>,
    density: f32,
}

struct SolidField {
    value: f32,
    gradient: vec3<f32>,
}

struct SolidTexture {
    base: vec3<u32>,
    weight: vec3<f32>,
}

fn solid_threshold(channel: u32) -> f32 {
    return select(0.5, channel_threshold(channel), !channel_categorical(channel));
}

fn solid_corner(channel: u32, unit: f32) -> f32 {
    if (channel_categorical(channel)) {
        return label_alpha(channel, unit);
    }
    return unit;
}

fn solid_texture(spot: Spot, local: vec3<f32>) -> SolidTexture {
    let p = local - vec3<f32>(0.5);
    let base = clamp(vec3<i32>(floor(p)), vec3<i32>(-1), vec3<i32>(i32(BRICK_SIDE) - 1));
    let weight = clamp(p - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(spot.tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    return SolidTexture(low, weight);
}

fn solid_field(
    channel: u32,
    component: u32,
    corner: array<vec4<f32>, 8>,
    weight: vec3<f32>,
) -> SolidField {
    var value: array<f32, 8>;
    for (var index = 0u; index < 8u; index += 1u) {
        value[index] = solid_corner(channel, corner[index][component]);
    }
    let near = mix(
        mix(value[0], value[1], weight.x),
        mix(value[2], value[3], weight.x),
        weight.y,
    );
    let far = mix(
        mix(value[4], value[5], weight.x),
        mix(value[6], value[7], weight.x),
        weight.y,
    );
    let dx = mix(
        mix(value[1] - value[0], value[3] - value[2], weight.y),
        mix(value[5] - value[4], value[7] - value[6], weight.y),
        weight.z,
    );
    let dy = mix(
        mix(value[2] - value[0], value[3] - value[1], weight.x),
        mix(value[6] - value[4], value[7] - value[5], weight.x),
        weight.z,
    );
    return SolidField(mix(near, far, weight.z), vec3<f32>(dx, dy, far - near));
}

fn solid_density(channel: u32, field: SolidField) -> f32 {
    let slope = length(field.gradient);
    if (slope <= 1.0e-9) {
        return select(0.0, 1.0, field.value >= solid_threshold(channel));
    }
    let distance = (field.value - solid_threshold(channel)) / slope;
    return smoothstep(-SOLID_SHELL, SOLID_SHELL, distance);
}

fn solid_basis(weight: vec3<f32>) -> array<f32, 8> {
    let x = vec3<f32>(1.0 - weight.x, weight.x, 0.0);
    let y = vec3<f32>(1.0 - weight.y, weight.y, 0.0);
    let z = vec3<f32>(1.0 - weight.z, weight.z, 0.0);
    return array<f32, 8>(
        x[0] * y[0] * z[0],
        x[1] * y[0] * z[0],
        x[0] * y[1] * z[0],
        x[1] * y[1] * z[0],
        x[0] * y[0] * z[1],
        x[1] * y[0] * z[1],
        x[0] * y[1] * z[1],
        x[1] * y[1] * z[1],
    );
}

fn solid_label(channel: u32, component: u32, corner: array<vec4<f32>, 8>, basis: array<f32, 8>) -> f32 {
    var best = corner[0][component];
    var share = -1.0;
    for (var index = 0u; index < 8u; index += 1u) {
        let label = corner[index][component];
        let held = select(1.0, label_alpha(channel, label), channel_categorical(channel));
        let reachable = basis[index] * held;
        if (reachable > share) {
            share = reachable;
            best = label;
        }
    }
    return best;
}

fn solid_sample(spot: Spot, local: vec3<f32>, packs: u32) -> SolidHit {
    let texture = solid_texture(spot, local);
    let basis = solid_basis(texture.weight);
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if ((packs & (1u << pack)) == 0u) {
            continue;
        }
        var corner: array<vec4<f32>, 8>;
        for (var index = 0u; index < 8u; index += 1u) {
            let offset = vec3<u32>(index & 1u, (index >> 1u) & 1u, (index >> 2u) & 1u);
            corner[index] = textureLoad(atlases[pack], texture.base + offset, 0);
        }
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_solid(channel) || !channel_active(channel)) {
                continue;
            }
            let field = solid_field(channel, component, corner, texture.weight);
            let density = solid_density(channel, field);
            if (density <= 0.0) {
                continue;
            }
            return SolidHit(
                true,
                channel,
                solid_label(channel, component, corner, basis),
                field.value,
                field.gradient,
                density,
            );
        }
    }
    return SolidHit(false, 0u, 0.0, 0.0, vec3<f32>(0.0), 0.0);
}

fn solid_albedo(hit: SolidHit) -> vec3<f32> {
    if (channel_categorical(hit.channel)) {
        return label_colour(hit.channel, hit.label);
    }
    return channel_tau(hit.channel, channel_threshold(hit.channel)).rgb;
}

fn solid_row(hit: SolidHit) -> u32 {
    return label_index(hit.channel, hit.label);
}