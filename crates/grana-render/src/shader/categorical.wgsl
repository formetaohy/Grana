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

fn categorical_texel(tap: BrickTap, local: vec3<f32>) -> vec3<u32> {
    return tap_atlas_texel(tap) + vec3<u32>(floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE))));
}

fn categorical_class(tap: BrickTap, local: vec3<f32>) -> Class {
    let texel = categorical_texel(tap, local);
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

fn categorical_presence(tap: BrickTap, local: vec3<f32>, channel: u32) -> f32 {
    let texel = categorical_texel(tap, local);
    let value = textureLoad(atlases[channel / PACK], texel, 0)[channel % PACK];
    return select(0.0, 1.0, label_alpha(channel, value) > 0.0);
}

fn categorical_normal(tap: BrickTap, local: vec3<f32>, channel: u32) -> vec3<f32> {
    let centre = floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE))) + vec3<f32>(0.5);
    let x = categorical_presence(tap, centre + vec3<f32>(1.0, 0.0, 0.0), channel)
        - categorical_presence(tap, centre - vec3<f32>(1.0, 0.0, 0.0), channel);
    let y = categorical_presence(tap, centre + vec3<f32>(0.0, 1.0, 0.0), channel)
        - categorical_presence(tap, centre - vec3<f32>(0.0, 1.0, 0.0), channel);
    let z = categorical_presence(tap, centre + vec3<f32>(0.0, 0.0, 1.0), channel)
        - categorical_presence(tap, centre - vec3<f32>(0.0, 0.0, 1.0), channel);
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

fn categorical_trace(
    origin: vec3<f32>,
    begin: f32,
    finish: f32,
    direction: vec3<f32>,
) -> Hit {
    if (!categorical_active() || finish <= begin) {
        return no_hit();
    }
    let stride = frame.sampling.z;
    var t = begin;
    var walk = walk_open(direction, begin, finish, volume_sight(origin, begin, direction));
    var cell_key = NO_CLASS;
    var occupied = true;
    var samples = 0u;
    var cells = 0u;
    while (t < finish && samples < frame.bounds.x && cells < frame.bounds.y) {
        if (!inside_volume(walk.sight)) {
            break;
        }
        if (t >= walk.exit) {
            walk = walk_open(direction, t, finish, volume_sight(origin, t, direction));
            cell_key = NO_CLASS;
            occupied = true;
            continue;
        }
        if (!walk.sight.usable) {
            cells += 1u;
            t = walk.exit;
            continue;
        }
        let slot = walk.sight.slot - 1u;
        let voxel = walk_voxel(walk, t);
        let coord = walk_cell(walk, voxel);
        let cell = cell_index(coord);
        if (cell != cell_key) {
            cell_key = cell;
            occupied = occupied_cell(slot, cell);
        }
        cells += 1u;
        if (!occupied) {
            let reach = walk_cell_span(walk, coord, voxel);
            let gap = stride * ceil(max(reach, 0.0) / stride);
            t = min(t + max(gap, stride), walk.exit);
            continue;
        }
        let local = walk_local(walk, voxel);
        let found = categorical_class(walk.tap, local);
        if (found.channel != NO_CLASS) {
            return Hit(
                label_alpha(found.channel, found.value) * channel_opacity(found.channel),
                t,
                channel_tau(found.channel, found.value).rgb,
                categorical_normal(walk.tap, local, found.channel),
                label_index(found.channel, found.value),
                label_selected(found.channel, found.value),
            );
        }
        samples += 1u;
        t = min(t + stride, finish);
    }
    return no_hit();
}