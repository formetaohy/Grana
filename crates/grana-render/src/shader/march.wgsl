const NO_ROW: u32 = 0xffffffffu;

const PICK_LABEL: u32 = 3u;

const LANE_EMPTY: f32 = -1.0e30;

struct March {
    depth: f32,
    row: u32,
}

struct ProjectionOutput {
    @location(0) depth: f32,
}

struct PickOutput {
    @location(0) identity: vec2<u32>,
    @builtin(frag_depth) depth: f32,
}

@group(5) @binding(0) var<storage, read_write> lane_records: array<vec4<f32>>;
@group(6) @binding(0) var frozen_statistics: texture_2d<f32>;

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

fn noise_spread(channel: u32, spot: Spot, gradient: vec3<f32>) -> f32 {
    let noise = channel_noise(channel);
    if (noise.y <= 0.0) {
        return 0.0;
    }
    let volume_ratio = spot.scale.x * spot.scale.y * spot.scale.z;
    if (volume_ratio <= 1.0e-6) {
        return 0.0;
    }
    let residual = noise.y * volume_ratio;
    let reach = dot(gradient, gradient);
    if (reach <= 1.0e-30) {
        return 0.0;
    }
    let covariance = vec3<f32>(
        residual * spot.scale.x * spot.scale.x * dot(volume_inverse(0u), volume_inverse(0u)),
        residual * spot.scale.y * spot.scale.y * dot(volume_inverse(1u), volume_inverse(1u)),
        residual * spot.scale.z * spot.scale.z * dot(volume_inverse(2u), volume_inverse(2u)),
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

fn field_at(pack: u32, channel: u32, component: u32, spot: Spot, voxel: vec3<f32>) -> f32 {
    let corners = spot_corners(pack, spot, voxel);
    if (channel_categorical(channel)) {
        return label_field(corners_value(corners, channel, component, true));
    }
    return scalar_field(channel, corners_blend(corners)[component]);
}

fn surface_hit(
    pack: u32,
    channel: u32,
    component: u32,
    spot: Spot,
    ray: VoxelRay,
    cursor: f32,
    stride: f32,
    begin: f32,
) -> f32 {
    var low = cursor - stride;
    if (low < begin || field_at(pack, channel, component, spot, voxel_at(ray, low)) >= 0.0) {
        return cursor;
    }
    var high = cursor;
    for (var round = 0u; round < REFINE_ROUNDS; round += 1u) {
        let middle = 0.5 * (low + high);
        let field = field_at(pack, channel, component, spot, voxel_at(ray, middle));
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
    spot: Spot,
    ray: VoxelRay,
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
    let hit = surface_hit(pack, channel, component, spot, ray, cursor, stride, begin);
    let voxel = voxel_at(ray, hit);
    let corners = spot_corners(pack, spot, voxel);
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
    let gradient = corners_normal(corners, channel, component, true, spot.scale);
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

fn surface_scalar(
    channel: u32,
    component: u32,
    pack: u32,
    spot: Spot,
    ray: VoxelRay,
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
    let hit = surface_hit(pack, channel, component, spot, ray, cursor, stride, begin);
    let voxel = voxel_at(ray, hit);
    let corners = spot_corners(pack, spot, voxel);
    let refined = corners_blend(corners)[component];
    if (channel_empty(channel, refined)) {
        return -1.0;
    }
    let alpha = channel_opacity(channel);
    if (alpha <= 0.0) {
        return -1.0;
    }
    let position = origin + direction * hit;
    let gradient = corners_normal(corners, channel, component, false, spot.scale);
    let spread = noise_spread(channel, spot, gradient);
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

fn march_volume(pixel: vec2<i32>, resolution: Resolution) -> March {
    var march: March;
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    let begin = resolution.start;
    let finish = resolution.exit;
    if (finish <= begin) {
        return march;
    }
    let origin = resolution.origin;
    let direction = resolution.direction;
    let ray = voxel_ray(origin, direction);
    var t = begin;
    var walk = walk_open(ray, begin, finish);
    var held = 0xffffffffu;
    var occupied = true;
    var samples = 0u;
    var cells = 0u;
    while (t < finish && samples < frame.bounds.w && cells < frame.bounds.y) {
        if (!inside_volume(walk_voxel(walk, t))) {
            break;
        }
        if (t >= walk.exit) {
            walk = walk_open(ray, t, finish);
            held = 0xffffffffu;
            occupied = true;
            continue;
        }
        let limit = min(walk.exit, finish);
        if (walk.spot.kind != SPOT_DATA) {
            cells += 1u;
            t = limit;
            continue;
        }
        let slot = walk.spot.tap.slot;
        if (!occupied_brick(slot)) {
            cells += 1u;
            t = limit;
            continue;
        }
        let stride = frame.march.x / spot_scale(walk.spot);
        let advance = max(length(walk.ray.rate) * stride, 1.0e-6);
        var cursor = t;
        while (cursor < limit && samples < frame.bounds.w && cells < frame.bounds.y) {
            cells += 1u;
            let voxel = walk_voxel(walk, cursor);
            let cell = cell_index(cell_coord(walk_local(walk, voxel)));
            if (cell != held) {
                held = cell;
                occupied = occupied_cell(slot, cell);
            }
            if (!occupied) {
                cursor = min(cursor + max(walk_cell_span(walk, voxel), stride), limit);
                continue;
            }
            let position = origin + direction * cursor;
            var grew = false;
            var nearest = limit;
            for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
                if (!pack_active(pack)) {
                    continue;
                }
                let corners = spot_corners(pack, walk.spot, voxel);
                let values = corners_blend(corners);
                for (var component = 0u; component < PACK; component += 1u) {
                    let channel = pack * PACK + component;
                    if (!channel_active(channel)) {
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
                                walk.spot,
                                ray,
                                origin,
                                direction,
                                cursor,
                                stride,
                                t,
                                corners_value(corners, channel, component, true),
                            );
                        } else {
                            hit = surface_scalar(
                                channel,
                                component,
                                pack,
                                walk.spot,
                                ray,
                                origin,
                                direction,
                                cursor,
                                stride,
                                t,
                                values[component],
                            );
                        }
                        grown = hit >= 0.0;
                        nearest = min(nearest, select(limit, hit, hit >= 0.0));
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
                return march;
            }
            cursor += stride;
            samples += 1u;
        }
        t = min(max(cursor, t), limit);
    }
    return march;
}

fn frozen(pixel: vec2<i32>) -> bool {
    if (frame.jitter.z <= 0.5) {
        return false;
    }
    return textureLoad(frozen_statistics, pixel, 0).z >= SETTLE_FROZEN;
}

@fragment
fn fs_main(input: VertexOutput) -> ProjectionOutput {
    let pixel = vec2<i32>(input.clip_position.xy);
    var march: March;
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    if (volume_active() && !frozen(pixel)) {
        reset_lanes();
        let ndc = jittered(pixel, input.ndc);
        let resolution = resolve(pixel, ndc, frame.lens);
        march = march_volume(pixel, resolution);
        store_lanes(pixel);
    }
    return ProjectionOutput(march.depth);
}

@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc, frame.lens);
    reset_lanes();
    let march = march_volume(pixel, resolution);
    if (march.row == NO_ROW) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL, march.row + 1u), march.depth);
}


