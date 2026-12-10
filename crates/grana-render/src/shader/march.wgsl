const NO_ROW: u32 = 0xffffffffu;

const PICK_LABEL: u32 = 3u;

const LANE_EMPTY: f32 = -1.0e30;

struct March {
    depth: f32,
    row: u32,
    traversed: bool,
    proven: bool,
}

struct PickOutput {
    @location(0) identity: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

@group(5) @binding(0) var<storage, read_write> lane_records: array<vec4<f32>>;

var<private> lane_state: array<vec4<f32>, CHANNEL_LIMIT>;

fn empty_lane(channel: u32) -> vec4<f32> {
    let mode = channel_projection(channel);
    if (mode == PROJECTION_BLEND) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    if (mode == PROJECTION_SHADING) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(0.0, 0.0, 0.0, LANE_EMPTY);
}

fn reset_lanes() {
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        lane_state[channel] = empty_lane(channel);
    }
}

fn lanes_shaded() -> bool {
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        if (channel_projection(channel) != PROJECTION_SHADING) {
            return false;
        }
        if (lane_state[channel].a <= 0.0) {
            return false;
        }
    }
    return true;
}

fn resolve_lane(channel: u32) -> vec4<f32> {
    let held = lane_state[channel];
    let mode = channel_projection(channel);
    if (mode == PROJECTION_BLEND) {
        return vec4<f32>(held.rgb, clamp(1.0 - held.a, 0.0, 1.0));
    }
    if (mode == PROJECTION_SHADING) {
        return held;
    }
    if (held.a <= 0.5 * LANE_EMPTY) {
        return vec4<f32>(0.0);
    }
    if (channel_categorical(channel)) {
        let alpha = clamp(held.a, 0.0, 1.0) * channel_opacity(channel);
        return vec4<f32>(held.rgb * alpha, alpha);
    }
    let value = held.a;
    let alpha = project_alpha(channel, value);
    return vec4<f32>(project_colour(channel, value) * alpha, alpha);
}

fn store_lanes(pixel: vec2<i32>) {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        lane_records[base + channel] = resolve_lane(channel);
    }
}

fn corner_value(corner: vec4<f32>, channel: u32, component: u32, categorical: bool) -> f32 {
    let value = corner[component];
    if (categorical) {
        return channel_present(channel, value);
    }
    return value;
}

fn corners_value(corners: Corners, channel: u32, component: u32, categorical: bool) -> f32 {
    let weight = corners.weight;
    let x00 = corner_value(corners.x00, channel, component, categorical);
    let x10 = corner_value(corners.x10, channel, component, categorical);
    let x01 = corner_value(corners.x01, channel, component, categorical);
    let x11 = corner_value(corners.x11, channel, component, categorical);
    let y00 = corner_value(corners.y00, channel, component, categorical);
    let y10 = corner_value(corners.y10, channel, component, categorical);
    let y01 = corner_value(corners.y01, channel, component, categorical);
    let y11 = corner_value(corners.y11, channel, component, categorical);
    return mix(
        mix(
            mix(x00, x10, weight.x),
            mix(x01, x11, weight.x),
            weight.y,
        ),
        mix(
            mix(y00, y10, weight.x),
            mix(y01, y11, weight.x),
            weight.y,
        ),
        weight.z,
    );
}

fn corners_normal(
    corners: Corners,
    channel: u32,
    component: u32,
    categorical: bool,
    scale: vec3<f32>,
) -> vec3<f32> {
    let weight = corners.weight;
    let x00 = corner_value(corners.x00, channel, component, categorical);
    let x10 = corner_value(corners.x10, channel, component, categorical);
    let x01 = corner_value(corners.x01, channel, component, categorical);
    let x11 = corner_value(corners.x11, channel, component, categorical);
    let y00 = corner_value(corners.y00, channel, component, categorical);
    let y10 = corner_value(corners.y10, channel, component, categorical);
    let y01 = corner_value(corners.y01, channel, component, categorical);
    let y11 = corner_value(corners.y11, channel, component, categorical);
    let along = mix(
        mix(x10 - x00, x11 - x01, weight.y),
        mix(y10 - y00, y11 - y01, weight.y),
        weight.z,
    );
    let across = mix(
        mix(x01 - x00, x11 - x10, weight.x),
        mix(y01 - y00, y11 - y10, weight.x),
        weight.z,
    );
    let through = mix(
        mix(y00 - x00, y10 - x10, weight.x),
        mix(y01 - x01, y11 - x11, weight.x),
        weight.y,
    );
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
        let corners = spot_corners(pack, walk.spot, voxel);
        return label_field(corners_value(corners, channel, component, true));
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
    component: u32,
    corners: Corners,
    position: vec3<f32>,
    advance: f32,
) -> bool {
    let coverage = corners_value(corners, channel, component, true);
    if (coverage <= 0.0) {
        return false;
    }
    let label = corners_label(corners, channel, component);
    if (label < 0.0) {
        return false;
    }
    let held = lane_state[channel];
    let mode = channel_projection(channel);
    if (mode == PROJECTION_MAXIMUM) {
        let weighted = coverage * label_alpha(channel, label);
        if (weighted <= held.a) {
            return false;
        }
        lane_state[channel] = vec4<f32>(project_colour(channel, label), weighted);
        if ((*march).row == NO_ROW) {
            (*march).row = label_index(channel, label);
        }
        return true;
    }
    if (mode == PROJECTION_BLEND) {
        let alpha = project_step_alpha(channel, label, advance) * coverage;
        if (alpha <= 0.0) {
            return false;
        }
        let colour = project_colour(channel, label) * label_alpha(channel, label);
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
    coverage: f32,
) -> f32 {
    let held = lane_state[channel];
    if (held.a > 0.0 || coverage < LABEL_ISOVALUE) {
        return -1.0;
    }
    let hit = surface_hit(walk, pack, channel, component, cursor, stride, begin);
    let voxel = voxel_at(walk.ray, hit);
    let corners = spot_corners(pack, walk.spot, voxel);
    if (corners_value(corners, channel, component, true) < LABEL_ISOVALUE) {
        return -1.0;
    }
    let label = corners_label(corners, channel, component);
    if (label < 0.0) {
        return -1.0;
    }
    let alpha = label_alpha(channel, label) * channel_opacity(channel);
    if (alpha <= 0.0) {
        return -1.0;
    }
    let position = origin + direction * hit;
    let gradient = corners_normal(corners, channel, component, true, walk.spot.scale);
    lane_state[channel] = shaded_lane(
        project_colour(channel, label),
        alpha,
        gradient,
        position,
        0.0,
    );
    if (lane_state[channel].a <= 0.0) {
        return -1.0;
    }
    if ((*march).row == NO_ROW) {
        (*march).row = label_index(channel, label);
    }
    return hit;
}

fn project_scalar(
    march: ptr<function, March>,
    channel: u32,
    component: u32,
    corners: Corners,
    value: f32,
    position: vec3<f32>,
    advance: f32,
) -> bool {
    let held = lane_state[channel];
    let mode = channel_projection(channel);
    if (mode == PROJECTION_MAXIMUM) {
        if (value <= held.a || project_alpha(channel, value) <= 0.0) {
            return false;
        }
        lane_state[channel] = vec4<f32>(0.0, 0.0, 0.0, value);
        (*march).row = label_index(channel, value);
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

fn walk_normal(walk: Walk, pack: u32, channel: u32, component: u32, voxel: vec3<f32>) -> vec3<f32> {
    return corners_normal(spot_corners(pack, walk.spot, voxel), channel, component, false, walk.spot.scale);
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
    let refined = walk_blend(walk, pack, voxel)[component];
    if (channel_empty(channel, refined)) {
        return -1.0;
    }
    let alpha = channel_opacity(channel);
    if (alpha <= 0.0) {
        return -1.0;
    }
    let position = origin + direction * hit;
    let gradient = walk_normal(walk, pack, channel, component, voxel);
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




struct MarchState {
    cursor: f32,
    edge: f32,
    depth: f32,
    row: u32,
    samples: u32,
    cells: u32,
    proven: u32,
    flags: u32,
}

const MARCH_STARTED: u32 = 1u;
const MARCH_DONE: u32 = 2u;

fn load_lanes(pixel: vec2<i32>) {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (channel_active(channel)) {
            lane_state[channel] = lane_records[base + channel];
        } else {
            lane_state[channel] = empty_lane(channel);
        }
    }
}

fn store_raw_lanes(pixel: vec2<i32>) {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (channel_active(channel)) {
            lane_records[base + channel] = lane_state[channel];
        }
    }
}

fn march_segment(pixel: vec2<i32>, resolution: Resolution, phase: f32, state: ptr<function, MarchState>) -> March {
    var march: March;
    if ((*state).flags & MARCH_STARTED) == 0u {
        march.depth = UNREACHED_DEPTH;
        march.row = NO_ROW;
    } else {
        march.depth = (*state).depth;
        march.row = (*state).row;
    }
    march.traversed = false;
    march.proven = false;
    let begin = resolution.start;
    let finish = resolution.exit;
    if (finish <= begin) {
        (*state).depth = march.depth;
        (*state).row = march.row;
        (*state).flags = (*state).flags | MARCH_STARTED | MARCH_DONE;
        march.traversed = true;
        march.proven = true;
        return march;
    }
    let origin = resolution.origin;
    let direction = resolution.direction;
    let ray = voxel_ray(origin, direction);
    var walk: Walk;
    var cursor: f32;
    var edge: f32;
    var samples = 0u;
    var cells = 0u;
    var proven = true;
    if ((*state).flags & MARCH_STARTED) == 0u {
        walk = walk_open(ray, pixel, direction, begin, finish);
        cursor = begin + clamp(phase, 0.0, 1.0) * walk.stride;
        edge = begin;
    } else {
        cursor = (*state).cursor;
        edge = (*state).edge;
        samples = (*state).samples;
        cells = (*state).cells;
        proven = (*state).proven != 0u;
        walk = walk_open(ray, pixel, direction, cursor, finish);
    }
    var segment_samples = 0u;
    var held = 0xffffffffu;
    var occupied = true;
    loop {
        if (cursor >= finish || segment_samples >= frame.bounds.x || samples >= frame.bounds.w || cells >= frame.bounds.y) {
            break;
        }
        if (!inside_volume(walk_voxel(walk, cursor))) {
            break;
        }
        if (cursor >= walk.exit) {
            walk = walk_open(ray, pixel, direction, cursor, finish);
            held = 0xffffffffu;
            occupied = true;
            continue;
        }
        cells += 1u;
        let stride = walk.stride;
        if (walk.spot.kind == SPOT_NONE) {
            proven = false;
        }
        if (walk.spot.kind != SPOT_DATA) {
            cursor = walk.exit;
            continue;
        }
        let slot = walk.spot.tap.slot;
        if (!occupied_brick(slot)) {
            cursor = walk.exit;
            continue;
        }
        let voxel = walk_voxel(walk, cursor);
        let local = spot_local(walk.spot, voxel);
        let cell = cell_index(cell_coord(local));
        if (cell != held) {
            held = cell;
            occupied = occupied_cell(slot, cell);
        }
        if (!occupied) {
            let span = cell_span(walk.spot, voxel, walk.ray.rate);
            if (stride > span) {
                proven = false;
            }
            cursor = min(cursor + max(span, stride), walk.exit);
            continue;
        }
        proven = false;
        let advance = max(min(cursor + 0.5 * stride, finish) - edge, 1.0e-6);
        edge = edge + advance;
        let position = origin + direction * cursor;
        var grew = false;
        var nearest = walk.exit;
        for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
            if (!pack_active(pack)) {
                continue;
            }
            let values = walk_blend(walk, pack, voxel);
            let corners = spot_corners(pack, walk.spot, voxel);
            for (var component = 0u; component < PACK; component += 1u) {
                let channel = pack_channel(pack, component);
                if (channel == CHANNEL_NONE || !channel_active(channel)) {
                    continue;
                }
                var grown = false;
                if (channel_projection(channel) == PROJECTION_SHADING) {
                    var hit = -1.0;
                    if (channel_categorical(channel)) {
                        hit = surface_label(
                            &march,
                            channel,
                            component,
                            pack,
                            walk,
                            origin,
                            direction,
                            cursor,
                            stride,
                            begin,
                            corners_value(corners, channel, component, true),
                        );
                    } else {
                        hit = surface_scalar(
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
                    }
                    grown = hit >= 0.0;
                    nearest = min(nearest, select(walk.exit, hit, hit >= 0.0));
                } else if (channel_categorical(channel)) {
                    grown = project_label(&march, channel, component, corners, position, advance);
                } else {
                    grown = project_scalar(
                        &march,
                        channel,
                        component,
                        corners,
                        values[component],
                        position,
                        advance,
                    );
                }
                grew = grown || grew;
            }
        }
        if (grew && march.depth >= UNREACHED_DEPTH) {
            march.depth = clip_depth(origin + direction * min(nearest, cursor));
        }
        if (lanes_shaded()) {
            (*state).cursor = cursor;
            (*state).edge = edge;
            (*state).samples = samples;
            (*state).cells = cells;
            (*state).proven = select(0u, 1u, proven);
            (*state).depth = march.depth;
            (*state).row = march.row;
            (*state).flags = (*state).flags | MARCH_STARTED | MARCH_DONE;
            return march;
        }
        cursor = cursor + stride;
        samples += 1u;
        segment_samples += 1u;
    }
    let exhausted = cursor >= finish || samples >= frame.bounds.w || cells >= frame.bounds.y
        || !inside_volume(walk_voxel(walk, cursor));
    (*state).cursor = cursor;
    (*state).edge = edge;
    (*state).samples = samples;
    (*state).cells = cells;
    (*state).proven = select(0u, 1u, proven);
    (*state).depth = march.depth;
    (*state).row = march.row;
    (*state).flags = (*state).flags | MARCH_STARTED | select(0u, MARCH_DONE, exhausted);
    march.traversed = samples < frame.bounds.w && cells < frame.bounds.y;
    march.proven = proven && march.traversed;
    return march;
}

fn march_volume(pixel: vec2<i32>, resolution: Resolution, phase: f32) -> March {
    var state = MarchState(0.0, 0.0, 0.0, 0u, 0u, 0u, 0u, 0u);
    var march = march_segment(pixel, resolution, phase, &state);
    for (var segment = 1u; segment < frame.bounds.z && (state.flags & MARCH_DONE) == 0u; segment += 1u) {
        march = march_segment(pixel, resolution, phase, &state);
    }
    return march;
}
