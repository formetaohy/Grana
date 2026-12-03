const SOLID_EXTINCTION: f32 = 8.0;

struct SolidHit {
    found: bool,
    channel: u32,
    label: f32,
}

struct SolidField {
    value: f32,
    gradient: vec3<f32>,
}

fn no_solid_hit() -> SolidHit {
    return SolidHit(false, 0u, 0.0);
}

fn solid_texel(tap: BrickTap, local: vec3<f32>) -> vec3<u32> {
    return tap_atlas_texel(tap)
        + vec3<u32>(floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE - 1.0))));
}

fn solid_corner(channel: u32, unit: f32) -> f32 {
    if (channel_categorical(channel)) {
        return label_alpha(channel, unit);
    }
    return unit;
}

fn solid_threshold(channel: u32) -> f32 {
    return select(0.5, channel_threshold(channel), !channel_categorical(channel));
}

fn solid_reached(channel: u32, unit: f32) -> bool {
    if (channel_categorical(channel)) {
        return label_alpha(channel, unit) > 0.0;
    }
    return unit >= channel_threshold(channel);
}

fn solid_coverage(field: SolidField, channel: u32) -> f32 {
    return clamp((field.value - solid_threshold(channel)) * 2.0 + 0.5, 0.0, 1.0);
}

fn solid_test(spot: Spot, local: vec3<f32>, packs: u32) -> SolidHit {
    let texel = solid_texel(spot.tap, local);
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if ((packs & (1u << pack)) == 0u) {
            continue;
        }
        let values = textureLoad(atlases[pack], texel, 0);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_solid(channel) || !channel_active(channel)) {
                continue;
            }
            let unit = values[component];
            if (solid_reached(channel, unit)) {
                return SolidHit(true, channel, unit);
            }
        }
    }
    return no_solid_hit();
}

fn solid_field(spot: Spot, hit: SolidHit, local: vec3<f32>) -> SolidField {
    let pack = hit.channel / PACK;
    let component = hit.channel % PACK;
    let p = local - vec3<f32>(0.5);
    let base = clamp(
        vec3<i32>(floor(p)),
        vec3<i32>(-1),
        vec3<i32>(i32(BRICK_SIDE) - 1),
    );
    let weight = clamp(p - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(spot.tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    var corner: array<f32, 8>;
    for (var index = 0u; index < 8u; index += 1u) {
        let offset = vec3<u32>(index & 1u, (index >> 1u) & 1u, (index >> 2u) & 1u);
        corner[index] = solid_corner(hit.channel, textureLoad(atlases[pack], low + offset, 0)[component]);
    }
    let near = mix(
        mix(corner[0], corner[1], weight.x),
        mix(corner[2], corner[3], weight.x),
        weight.y,
    );
    let far = mix(
        mix(corner[4], corner[5], weight.x),
        mix(corner[6], corner[7], weight.x),
        weight.y,
    );
    let dx = mix(
        mix(corner[1] - corner[0], corner[3] - corner[2], weight.y),
        mix(corner[5] - corner[4], corner[7] - corner[6], weight.y),
        weight.z,
    );
    let dy = mix(
        mix(corner[2] - corner[0], corner[3] - corner[1], weight.x),
        mix(corner[6] - corner[4], corner[7] - corner[5], weight.x),
        weight.z,
    );
    return SolidField(mix(near, far, weight.z), vec3<f32>(dx, dy, far - near));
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
