const NO_CLASS: u32 = 0xffffffffu;

struct Class {
    channel: u32,
    value: f32,
}

struct Hit {
    alpha: f32,
    reach: f32,
    albedo: vec3<f32>,
    normal: vec3<f32>,
    row: u32,
    selected: f32,
}

fn no_hit() -> Hit {
    return Hit(0.0, UNREACHED_DEPTH, vec3<f32>(0.0), vec3<f32>(0.0), NO_CLASS, 0.0);
}

fn categorical_texel(spot: Spot, local: vec3<f32>) -> vec3<u32> {
    return tap_atlas_texel(spot.tap)
        + vec3<u32>(floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE))));
}

fn categorical_class(spot: Spot, voxel: vec3<f32>) -> Class {
    let texel = categorical_texel(spot, spot_local(spot, voxel));
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack) || !pack_categorical(pack)) {
            continue;
        }
        let values = textureLoad(atlases[pack], texel, 0);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_categorical(channel) || !channel_active(channel)) {
                continue;
            }
            let value = values[component];
            if (label_alpha(channel, value) <= 0.0) {
                continue;
            }
            return Class(channel, value);
        }
    }
    return Class(NO_CLASS, 0.0);
}

fn categorical_presence(spot: Spot, local: vec3<f32>, channel: u32) -> f32 {
    let texel = categorical_texel(spot, local);
    let value = textureLoad(atlases[channel / PACK], texel, 0)[channel % PACK];
    return select(0.0, 1.0, label_alpha(channel, value) > 0.0);
}

fn categorical_normal(spot: Spot, voxel: vec3<f32>, channel: u32) -> vec3<f32> {
    let centre = floor(spot_local(spot, voxel)) + vec3<f32>(0.5);
    let x = categorical_presence(spot, centre + vec3<f32>(1.0, 0.0, 0.0), channel)
        - categorical_presence(spot, centre - vec3<f32>(1.0, 0.0, 0.0), channel);
    let y = categorical_presence(spot, centre + vec3<f32>(0.0, 1.0, 0.0), channel)
        - categorical_presence(spot, centre - vec3<f32>(0.0, 1.0, 0.0), channel);
    let z = categorical_presence(spot, centre + vec3<f32>(0.0, 0.0, 1.0), channel)
        - categorical_presence(spot, centre - vec3<f32>(0.0, 0.0, 1.0), channel);
    let gradient = volume_gradient(vec3<f32>(x, y, z));
    if (dot(gradient, gradient) <= 1.0e-20) {
        return frame.forward.xyz;
    }
    return normalize(-gradient);
}

fn categorical_lighting(albedo: vec3<f32>, normal: vec3<f32>, world: vec3<f32>, selected: f32) -> vec3<f32> {
    let cosine = max(dot(normal, frame.light.xyz), 0.0);
    var visibility = 1.0;
    let strength = clamp(frame.march.y, 0.0, 1.0);
    if (strength > 0.0) {
        let lifted = world + normal * frame.light_reach.z;
        let sun = sun_transmittance(
            shadow_coordinate(frame.light_view, lifted),
            shadow_bias(frame.light_reach, normal, frame.light.xyz),
        );
        visibility = mix(1.0, sun, strength);
    }
    var color = albedo * min(frame.shading.x + frame.shading.y * cosine * visibility, 1.0);
    if (selected > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn categorical_packs() -> u32 {
    var mask = 0u;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (pack_active(pack) && pack_categorical(pack)) {
            mask |= 1u << pack;
        }
    }
    return mask;
}

fn categorical_trace(
    origin: vec3<f32>,
    begin: f32,
    finish: f32,
    direction: vec3<f32>,
) -> Hit {
    if (!categorical_active() || finish <= begin) {
        return no_hit();
    }
    let packs = categorical_packs();
    let ray = voxel_ray(origin, direction);
    var dda = dda_open(voxel_at(ray, begin), begin, ray.rate);
    var spot = volume_spot(dda.voxel);
    var key = vec3<u32>(0xffffffffu);
    var steps = 0u;
    while (dda.t < finish && steps < frame.bounds.z) {
        if (!inside_volume(dda.voxel)) {
            break;
        }
        steps += 1u;
        let voxel = volume_cell(dda.voxel);
        let field = level_field(0u);
        let cell = brick_of(field.grid.xyz, field.dims.xyz, voxel);
        if (any(cell != key)) {
            key = cell;
            spot = volume_spot(voxel);
        }
        if (spot.kind != SPOT_DATA) {
            let box = spot_box(spot);
            dda = dda_skip(dda, ray, box_exit(box[0], box[1], dda.voxel, ray.rate), finish);
            continue;
        }
        let slot = spot.tap.slot;
        if (!categorical_brick(slot, packs)) {
            let box = spot_box(spot);
            dda = dda_skip(dda, ray, box_exit(box[0], box[1], dda.voxel, ray.rate), finish);
            continue;
        }
        let index = cell_index(cell_coord(spot_local(spot, voxel)));
        if (!categorical_cell(slot, index, packs)) {
            let box = spot_cell_box(spot, voxel);
            dda = dda_skip(dda, ray, box_exit(box[0], box[1], dda.voxel, ray.rate), finish);
            continue;
        }
        let found = categorical_class(spot, voxel);
        if (found.channel != NO_CLASS) {
            return Hit(
                label_alpha(found.channel, found.value) * channel_opacity(found.channel),
                dda.t,
                channel_tau(found.channel, found.value).rgb,
                categorical_normal(spot, voxel, found.channel),
                label_index(found.channel, found.value),
                label_selected(found.channel, found.value),
            );
        }
        dda = dda_advance(dda, ray);
    }
    return no_hit();
}