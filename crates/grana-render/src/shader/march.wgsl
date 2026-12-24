const SHADE_VOLUME_ROUGHNESS: f32 = 0.42;

fn project_shaded(albedo: vec3<f32>, normal: vec3<f32>, position: vec3<f32>, normal_spread: f32) -> vec3<f32> {
    let view = view_direction(position);
    let facing = select(normal, -normal, dot(normal, view) < 0.0);
    return shade_surface(
        albedo,
        SHADE_VOLUME_ROUGHNESS,
        0.0,
        facing,
        view,
        frame.light.xyz,
        1.0,
        frame.shading.x,
        frame.shading.y,
        1.0,
        normal_spread,
    );
}

const NO_ROW: u32 = 0xffffffffu;

struct March {
    depth: f32,
    row: u32,
    channel: u32,
}


var<private> lane_state: array<vec4<f32>, MARCH_LANES>;

fn reset_lanes() {
    for (var mask = frame.packs.x; mask != 0u; mask &= mask - 1u) {
        let channel = firstTrailingBit(mask);
        lane_state[channel] = empty_lane(channel);
    }
}

fn lanes_shaded() -> bool {
    if (frame.packs.x != frame.packs.w) {
        return false;
    }
    for (var mask = frame.packs.w; mask != 0u; mask &= mask - 1u) {
        if (lane_state[firstTrailingBit(mask)].a <= 0.0) {
            return false;
        }
    }
    return true;
}

fn compose_lanes() -> vec4<f32> {
    var colour = vec3<f32>(0.0);
    var held = 1.0;
    var opaque = 0.0;
    for (var mask = frame.packs.x; mask != 0u; mask &= mask - 1u) {
        let channel = firstTrailingBit(mask);
        let lane = resolve_lane(channel, lane_state[channel]);
        colour += held * lane.rgb;
        held *= 1.0 - clamp(lane.a, 0.0, 1.0);
        if (channel_projection(channel) == PROJECTION_ADDITIVE) {
            opaque = 1.0;
        }
    }
    return vec4<f32>(colour, max(1.0 - held, opaque));
}

struct Field {
    front: vec4<f32>,
    back: vec4<f32>,
    weight: vec3<f32>,
}

fn component_field(c: Corners, i: u32) -> Field {
    return Field(
        vec4<f32>(c.x00[i], c.x10[i], c.x01[i], c.x11[i]),
        vec4<f32>(c.y00[i], c.y10[i], c.y01[i], c.y11[i]),
        c.weight,
    );
}

fn interpolate(plane: vec4<f32>, weight: vec2<f32>) -> f32 {
    let rows = mix(plane.xz, plane.yw, weight.x);
    return mix(rows.x, rows.y, weight.y);
}

fn coverage(field: Field) -> f32 {
    let w = field.weight;
    return mix(interpolate(field.front, w.xy), interpolate(field.back, w.xy), w.z);
}

struct StrongestLabel {
    label: u32,
    weight: f32,
}

fn strongest_label(values: vec4<u32>, weights: vec4<f32>) -> StrongestLabel {
    let best = max(max(weights.x, weights.y), max(weights.z, weights.w));
    if (best <= 0.0) {
        return StrongestLabel(0u, 0.0);
    }
    if (weights.x == best) {
        return StrongestLabel(values.x, best);
    }
    if (weights.y == best) {
        return StrongestLabel(values.y, best);
    }
    if (weights.z == best) {
        return StrongestLabel(values.z, best);
    }
    return StrongestLabel(values.w, best);
}

fn label_presence(values: LabelCorners) -> Field {
    let w = values.weight;
    return Field(
        vec4<f32>(
            f32(values.x00 != 0u),
            f32(values.x10 != 0u),
            f32(values.x01 != 0u),
            f32(values.x11 != 0u),
        ),
        vec4<f32>(
            f32(values.y00 != 0u),
            f32(values.y10 != 0u),
            f32(values.y01 != 0u),
            f32(values.y11 != 0u),
        ),
        w,
    );
}

fn winning_label(values: LabelCorners, mask: Field) -> StrongestLabel {
    let w = values.weight;
    let xy = vec4<f32>(1.0 - w.x, w.x, 1.0 - w.x, w.x) * vec4<f32>(1.0 - w.y, 1.0 - w.y, w.y, w.y);
    let front = strongest_label(
        vec4<u32>(values.x00, values.x10, values.x01, values.x11),
        xy * (1.0 - w.z) * mask.front,
    );
    let back = strongest_label(
        vec4<u32>(values.y00, values.y10, values.y01, values.y11),
        xy * w.z * mask.back,
    );
    if (back.weight > front.weight) {
        return back;
    }
    return front;
}

fn field_normal(field: Field, scale: vec3<f32>) -> vec3<f32> {
    let w = field.weight;
    let p = field.front;
    let q = field.back;
    let along = mix(mix(p.y - p.x, p.w - p.z, w.y), mix(q.y - q.x, q.w - q.z, w.y), w.z);
    let across = mix(mix(p.z - p.x, p.w - p.y, w.x), mix(q.z - q.x, q.w - q.y, w.x), w.z);
    let through = interpolate(q - p, w.xy);
    return volume_gradient(vec3<f32>(along, across, through) * scale);
}

fn noise_spread(channel: u32, scale: vec3<f32>, gradient: vec3<f32>) -> f32 {
    let noise = channel_noise(channel);
    if (noise.y <= 0.0) {
        return 0.0;
    }
    let volume_ratio = scale.x * scale.y * scale.z;
    if (volume_ratio <= 1.0e-6) {
        return 0.0;
    }
    let residual = noise.y * volume_ratio;
    let reach = dot(gradient, gradient);
    if (reach <= 1.0e-30) {
        return 0.0;
    }
    let covariance = vec3<f32>(
        residual * scale.x * scale.x * dot(volume_inverse(0u), volume_inverse(0u)),
        residual * scale.y * scale.y * dot(volume_inverse(1u), volume_inverse(1u)),
        residual * scale.z * scale.z * dot(volume_inverse(2u), volume_inverse(2u)),
    );
    let total = covariance.x + covariance.y + covariance.z;
    let unit = gradient * inverseSqrt(reach);
    let axial = covariance.x * unit.x * unit.x
        + covariance.y * unit.y * unit.y
        + covariance.z * unit.z * unit.z;
    return max(total - axial, 0.0) / reach;
}

fn shaded_lane(
    albedo: vec3<f32>,
    alpha: f32,
    gradient: vec3<f32>,
    position: vec3<f32>,
    normal_spread: f32,
) -> vec4<f32> {
    let reach = dot(gradient, gradient);
    if (reach <= 1.0e-30) {
        return vec4<f32>(0.0);
    }
    let radiance = project_shaded(albedo, -gradient * inverseSqrt(reach), position, normal_spread);
    return vec4<f32>(radiance * alpha, alpha);
}

const REFINE_ROUNDS: u32 = 6u;

fn scalar_field(channel: u32, value: f32) -> f32 {
    return value - channel_threshold(channel);
}

fn label_field(coverage: f32) -> f32 {
    return coverage - LABEL_ISOVALUE;
}

fn walk_blend(walk: Walk, pack: u32, voxel: vec3<f32>) -> vec4<f32> {
    return spot_blend(pack, walk.spot, voxel);
}

fn field_at(walk: Walk, pack: u32, channel: u32, component: u32, voxel: vec3<f32>) -> f32 {
    if (channel_categorical(channel)) {
        let corners = spot_label_corners(pack, walk.spot, voxel);
        return label_field(coverage(label_presence(corners)));
    }
    return scalar_field(channel, walk_blend(walk, pack, voxel)[component]);
}

fn surface_hit(
    walk: Walk,
    pack: u32,
    channel: u32,
    component: u32,
    cursor: f32,
    stride: f32,
    begin: f32,
) -> f32 {
    var low = cursor - stride;
    if (low < begin || field_at(walk, pack, channel, component, voxel_at(walk.ray, low)) >= 0.0) {
        return cursor;
    }
    var high = cursor;
    for (var round = 0u; round < REFINE_ROUNDS; round += 1u) {
        let middle = 0.5 * (low + high);
        let field = field_at(walk, pack, channel, component, voxel_at(walk.ray, middle));
        if (field < 0.0) {
            low = middle;
        } else {
            high = middle;
        }
    }
    return 0.5 * (low + high);
}

fn project_label(
    march: ptr<function, March>,
    channel: u32,
    corners: LabelCorners,
    advance: f32,
) -> bool {
    let mask = label_presence(corners);
    let amount = coverage(mask);
    if (amount <= 0.0) {
        return false;
    }
    let winner = winning_label(corners, mask);
    if (winner.label == 0u || winner.weight <= 0.0) {
        return false;
    }
    let label = winner.label;
    let held = lane_state[channel];
    let mode = channel_projection(channel);
    if (mode == PROJECTION_MAXIMUM) {
        let weighted = amount * label_alpha(channel, label);
        if (weighted <= held.a) {
            return false;
        }
        lane_state[channel] = vec4<f32>(categorical_colour(channel, label), weighted);
        if ((*march).row == NO_ROW) {
            (*march).row = label;
            (*march).channel = channel;
        }
        return true;
    }
    if (mode == PROJECTION_BLEND) {
        let alpha = categorical_step_alpha(channel, label, advance) * amount;
        if (alpha <= 0.0) {
            return false;
        }
        let colour = categorical_colour(channel, label) * label_alpha(channel, label);
        lane_state[channel] = vec4<f32>(held.rgb + held.a * alpha * colour, held.a * (1.0 - alpha));
        return true;
    }
    return false;
}

fn surface_label(
    march: ptr<function, March>,
    channel: u32,
    component: u32,
    pack: u32,
    walk: Walk,
    origin: vec3<f32>,
    direction: vec3<f32>,
    cursor: f32,
    stride: f32,
    begin: f32,
    amount: f32,
) -> f32 {
    let held = lane_state[channel];
    if (held.a > 0.0 || amount < LABEL_ISOVALUE) {
        return -1.0;
    }
    let hit = surface_hit(walk, pack, channel, component, cursor, stride, begin);
    let voxel = voxel_at(walk.ray, hit);
    let corners = spot_label_corners(pack, walk.spot, voxel);
    let mask = label_presence(corners);
    if (coverage(mask) < LABEL_ISOVALUE) {
        return -1.0;
    }
    let winner = winning_label(corners, mask);
    if (winner.label == 0u || winner.weight <= 0.0) {
        return -1.0;
    }
    let label = winner.label;
    let alpha = label_alpha(channel, label) * channel_opacity(channel);
    if (alpha <= 0.0) {
        return -1.0;
    }
    let position = origin + direction * hit;
    let gradient = field_normal(mask, walk.spot.scale);
    lane_state[channel] = shaded_lane(
        categorical_colour(channel, label),
        alpha,
        gradient,
        position,
        0.0,
    );
    if (lane_state[channel].a <= 0.0) {
        return -1.0;
    }
    if ((*march).row == NO_ROW) {
        (*march).row = label;
        (*march).channel = channel;
    }
    return hit;
}

fn project_scalar(
    march: ptr<function, March>,
    channel: u32,
    value: f32,
    advance: f32,
) -> bool {
    let held = lane_state[channel];
    let mode = channel_projection(channel);
    if (mode == PROJECTION_MAXIMUM || mode == PROJECTION_ADDITIVE) {
        if (value <= held.a || (mode == PROJECTION_MAXIMUM && project_alpha(channel, value) <= 0.0)) {
            return false;
        }
        lane_state[channel] = vec4<f32>(0.0, 0.0, 0.0, value);
        return true;
    }
    if (channel_empty(channel, value)) {
        return false;
    }
    if (mode == PROJECTION_BLEND) {
        let alpha = project_step_alpha(channel, value, advance);
        if (alpha <= 0.0) {
            return false;
        }
        lane_state[channel] = vec4<f32>(
            held.rgb + held.a * alpha * project_colour(channel, value),
            held.a * (1.0 - alpha),
        );
        return true;
    }
    return false;
}

fn surface_scalar(
    channel: u32,
    component: u32,
    pack: u32,
    walk: Walk,
    origin: vec3<f32>,
    direction: vec3<f32>,
    cursor: f32,
    stride: f32,
    begin: f32,
    value: f32,
) -> f32 {
    let held = lane_state[channel];
    if (held.a > 0.0 || channel_empty(channel, value)) {
        return -1.0;
    }
    let hit = surface_hit(walk, pack, channel, component, cursor, stride, begin);
    let voxel = voxel_at(walk.ray, hit);
    let corners = spot_corners(pack, walk.spot, voxel);
    let refined = corners_blend(corners)[component];
    if (channel_empty(channel, refined)) {
        return -1.0;
    }
    let alpha = channel_opacity(channel);
    if (alpha <= 0.0) {
        return -1.0;
    }
    let position = origin + direction * hit;
    let gradient = field_normal(component_field(corners, component), walk.spot.scale);
    let spread = noise_spread(channel, walk.spot.scale, gradient);
    lane_state[channel] = shaded_lane(
        project_colour(channel, refined),
        alpha,
        gradient,
        position,
        spread,
    );
    if (lane_state[channel].a <= 0.0) {
        return -1.0;
    }
    return hit;
}

fn march_step_at(
    march: ptr<function, March>,
    origin: vec3<f32>,
    direction: vec3<f32>,
    walk: Walk,
    cursor: f32,
    stride: f32,
    advance: f32,
    begin: f32,
) {
    let voxel = walk_voxel(walk, cursor);
    var grew = false;
    var nearest = walk.exit;
    for (var packs = frame.packs.y; packs != 0u; packs &= packs - 1u) {
        let pack = firstTrailingBit(packs);
        let first = pack_channel(pack, 0u);
        if (first != CHANNEL_NONE && channel_categorical(first)) {
            if (!channel_active(first)) {
                continue;
            }
            let corners = spot_label_corners(pack, walk.spot, voxel);
            if (channel_projection(first) == PROJECTION_SHADING) {
                let amount = coverage(label_presence(corners));
                let hit = surface_label(
                    march,
                    first,
                    0u,
                    pack,
                    walk,
                    origin,
                    direction,
                    cursor,
                    stride,
                    begin,
                    amount,
                );
                if (hit >= 0.0) {
                    grew = true;
                    nearest = min(nearest, hit);
                }
            } else if (project_label(march, first, corners, advance)) {
                grew = true;
            }
            continue;
        }
        let corners = spot_corners(pack, walk.spot, voxel);
        let values = corners_blend(corners);
        for (var component = 0u; component < min(PACK, MARCH_LANES); component += 1u) {
            let channel = pack_channel(pack, component);
            if (channel == CHANNEL_NONE || !channel_active(channel)) {
                continue;
            }
            var grown = false;
            if (channel_projection(channel) == PROJECTION_SHADING) {
                let hit = surface_scalar(
                    channel,
                    component,
                    pack,
                    walk,
                    origin,
                    direction,
                    cursor,
                    stride,
                    begin,
                    values[component],
                );
                grown = hit >= 0.0;
                nearest = min(nearest, select(walk.exit, hit, hit >= 0.0));
            } else {
                grown = project_scalar(march, channel, values[component], advance);
            }
            grew = grown || grew;
        }
    }
    if (grew && (*march).depth >= UNREACHED_DEPTH) {
        (*march).depth = clip_depth(origin + direction * min(nearest, cursor));
    }
}

fn march_volume(pixel: vec2<i32>, resolution: Resolution, phase: f32) -> March {
    var march: March;
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    march.channel = NO_ROW;
    let begin = resolution.start;
    let finish = resolution.exit;
    if (finish <= begin) {
        return march;
    }
    let ray = voxel_ray(resolution.origin, resolution.direction);
    var walk = walk_open(ray, resolution.direction, begin, finish);
    var cursor = begin + clamp(phase, 0.0, 1.0) * walk.stride;
    var edge = begin;
    var iterations = 0u;
    loop {
        if (iterations >= frame.march_bound.x || cursor >= finish || !inside_volume(walk_voxel(walk, cursor))) {
            break;
        }
        if (cursor >= walk.exit) {
            walk = walk_open(ray, resolution.direction, cursor, finish);
            iterations += 1u;
        }
        if (walk.spot.kind != SPOT_DATA || !occupied_brick(walk.spot)) {
            cursor = walk.exit;
            iterations += 1u;
            continue;
        }
        var held = 0xffffffffu;
        var occupied = true;
        while (cursor < walk.exit && iterations < frame.march_bound.x) {
            iterations += 1u;
            let voxel = walk_voxel(walk, cursor);
            if (!inside_volume(voxel)) {
                return march;
            }
            let cell = cell_index(cell_coord(spot_local(walk.spot, voxel)));
            if (cell != held) {
                held = cell;
                occupied = occupied_cell(walk.spot, cell);
            }
            if (!occupied) {
                let span = cell_span(walk.spot, voxel, walk.ray.rate);
                cursor += min(max(span, walk.stride), walk.exit - cursor);
                continue;
            }
            let advance = max(min(cursor + 0.5 * walk.stride, 1.0e20) - edge, 1.0e-6);
            edge += advance;
            if (occupied) {
                march_step_at(&march, resolution.origin, resolution.direction, walk, cursor, walk.stride, advance, begin);
                if (lanes_shaded()) {
                    return march;
                }
            }
            cursor += walk.stride;
        }
    }
    return march;
}
