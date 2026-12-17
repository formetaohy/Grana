struct LevelField {
    scale: vec4<f32>,
    shift: vec4<f32>,
    grid: vec4<u32>,
    dims: vec4<f32>,
    span: vec4<u32>,
}

struct FrameData {
    view_projection: mat4x4<f32>,
    inv_view_projection: mat4x4<f32>,
    eye: vec4<f32>,
    light: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    region_center: vec4<f32>,
    region_axis: array<vec4<f32>, 3>,
    atlas: vec4<u32>,
    shading: vec4<f32>,
    march: vec4<f32>,
    viewport: vec4<f32>,
    jitter: vec4<f32>,
    planes: array<vec4<f32>, 6>,
    light_view: mat4x4<f32>,
    light_inverse: mat4x4<f32>,
    light_reach: vec4<f32>,
    oit: vec4<u32>,
    clip: vec4<f32>,
    tag: vec4<u32>,
    dims: vec4<f32>,
    origin: vec4<f32>,
    axes: array<vec4<f32>, 3>,
    inverses: array<vec4<f32>, 3>,
    projection: vec4<f32>,
    lens: vec4<f32>,
    sampling: vec4<f32>,
    slice: vec4<f32>,
    slice_view: vec4<f32>,
    occupancy: vec4<f32>,
    packs: vec4<u32>,
    levels: array<LevelField, LEVEL_LIMIT>,
    window: vec4<u32>,
    pack_channels: array<vec4<u32>, PACK_LIMIT>,
    march_bound: vec4<u32>,
}

struct ChannelData {
    opacity: f32,
    start: f32,
    inverse: f32,
    threshold: f32,
    projection: f32,
    categorical: f32,
    label_identity: f32,
    palette_base: f32,
    palette_width: f32,
    noise_value: f32,
    noise_gradient: f32,
    zone_start: f32,
    zone_end: f32,
}

@group(0) @binding(0) var<uniform> frame: FrameData;
@group(0) @binding(2) var<storage, read> channels: array<ChannelData>;
@group(0) @binding(4) var<storage, read> palette: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> labels: array<u32>;
@group(0) @binding(7) var<storage, read> label_spans: array<vec2<u32>>;

const MINIMUM_TRANSMITTANCE: f32 = 0.003;

fn pcg2d(input: vec2<u32>) -> vec2<u32> {
    var v = input * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u, 16u);
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u, 16u);
    return v;
}

fn hp_mix(input: u32) -> u32 {
    var value = input;
    value ^= value >> 16u;
    value *= 0x21f0aaadu;
    value ^= value >> 15u;
    value *= 0xd35a2d97u;
    value ^= value >> 15u;
    return value ^ 0xe6fe3bebu;
}

struct CameraRay {
    origin: vec3<f32>,
    direction: vec3<f32>,
}

fn orthographic() -> bool {
    return frame.projection.x > 0.5;
}

fn unproject(ndc: vec3<f32>) -> vec3<f32> {
    let homogeneous = frame.inv_view_projection * vec4<f32>(ndc, 1.0);
    return homogeneous.xyz / homogeneous.w;
}

fn lens_origin_at(lens: vec4<f32>) -> vec3<f32> {
    return frame.eye.xyz
        + frame.right.xyz * (lens.x * frame.projection.z)
        + frame.up.xyz * (lens.y * frame.projection.w);
}

fn lens_origin() -> vec3<f32> {
    return lens_origin_at(frame.lens);
}

fn camera_ray(ndc: vec2<f32>, lens: vec4<f32>) -> CameraRay {
    if (orthographic()) {
        let origin = frame.eye.xyz
            + frame.right.xyz * (ndc.x * frame.projection.z)
            + frame.up.xyz * (ndc.y * frame.projection.w);
        return CameraRay(origin, frame.forward.xyz);
    }
    let central = normalize(unproject(vec3<f32>(ndc, 1.0)) - frame.eye.xyz);
    let origin = lens_origin_at(lens);
    let focus = frame.eye.xyz + central * lens.z;
    return CameraRay(origin, normalize(focus - origin));
}

fn view_direction(point: vec3<f32>) -> vec3<f32> {
    if (orthographic()) {
        return -frame.forward.xyz;
    }
    return normalize(frame.eye.xyz - point);
}

fn clip_depth(world: vec3<f32>) -> f32 {
    let clip = frame.view_projection * vec4<f32>(world, 1.0);
    return clamp(clip.z / clip.w, 0.0, 1.0);
}

fn lens_shift(clip_w: f32) -> vec2<f32> {
    return frame.lens.xy * (clip_w / frame.lens.z - 1.0);
}

fn pixel_world(distance: f32) -> f32 {
    return select(distance, 1.0, orthographic()) / max(frame.sampling.x, 1.0e-6);
}

fn level_measure(voxel: vec3<f32>, direction: vec3<f32>) -> f32 {
    let world = volume_world(voxel / frame.dims.xyz);
    let width = pixel_world(distance(frame.eye.xyz, world));
    var need = vec3<f32>(1.0e30);
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let extent = length(frame.axes[axis].xyz);
        let cosine = abs(dot(direction, frame.axes[axis].xyz)) / max(extent, 1.0e-9);
        let reach = width * sqrt(max(1.0 - cosine * cosine, 0.0));
        need[axis] = reach / max(extent, 1.0e-9);
    }
    let count = window_count();
    var measure = f32(count - 1u);
    for (var rank = 0u; rank + 1u < count; rank += 1u) {
        let fine = level_violation(rank, need);
        let coarse = level_violation(rank + 1u, need);
        if (coarse >= 1.0) {
            measure = f32(rank + 1u);
            continue;
        }
        let ratio = fine / coarse;
        if (fine > 1.0 && ratio > 1.0) {
            measure = f32(rank) + clamp(log(fine) / log(ratio), 0.0, 1.0);
        } else {
            measure = f32(rank);
        }
        break;
    }
    return max(measure, 0.0);
}

fn level_violation(rank: u32, need: vec3<f32>) -> f32 {
    let dims = level_field(rank).dims.xyz;
    let ratio = dims / frame.dims.xyz;
    let margin = min(need.x * ratio.x, min(need.y * ratio.y, need.z * ratio.z));
    return max(margin, 1.0e-9);
}

fn level_rank(measure: f32) -> u32 {
    return u32(clamp(floor(measure), 0.0, f32(window_count()) - 0.5));
}

fn volume_origin() -> vec3<f32> {
    return frame.origin.xyz;
}

fn volume_axis(axis: u32) -> vec3<f32> {
    return frame.axes[axis].xyz;
}

fn volume_inverse(axis: u32) -> vec3<f32> {
    return frame.inverses[axis].xyz;
}

fn volume_world(uvw: vec3<f32>) -> vec3<f32> {
    let dims = frame.dims.xyz;
    return volume_origin()
        + volume_axis(0u) * (uvw.x * dims.x)
        + volume_axis(1u) * (uvw.y * dims.y)
        + volume_axis(2u) * (uvw.z * dims.z);
}

fn volume_local(point: vec3<f32>) -> vec3<f32> {
    let offset = point - volume_origin();
    let voxel = vec3<f32>(
        dot(volume_inverse(0u), offset),
        dot(volume_inverse(1u), offset),
        dot(volume_inverse(2u), offset),
    );
    return voxel / frame.dims.xyz;
}

fn volume_rate(direction: vec3<f32>) -> vec3<f32> {
    let voxel = vec3<f32>(
        dot(volume_inverse(0u), direction),
        dot(volume_inverse(1u), direction),
        dot(volume_inverse(2u), direction),
    );
    return voxel / frame.dims.xyz;
}

fn volume_gradient(gradient: vec3<f32>) -> vec3<f32> {
    return gradient.x * volume_inverse(0u)
        + gradient.y * volume_inverse(1u)
        + gradient.z * volume_inverse(2u);
}

fn window_count() -> u32 {
    return frame.window.x;
}

fn pixel_slot(pixel: vec2<i32>) -> u32 {
    let at = vec2<u32>(max(pixel - vec2<i32>(frame.viewport.xy), vec2<i32>(0)));
    return at.y * u32(frame.viewport.z) + at.x;
}

fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}

fn level_position(field: LevelField, voxel: vec3<f32>) -> vec3<f32> {
    return voxel * field.scale.xyz + field.shift.xyz;
}

fn level_voxel(field: LevelField, position: vec3<f32>) -> vec3<f32> {
    return (position - field.shift.xyz) / field.scale.xyz;
}

fn channel_opacity(index: u32) -> f32 {
    return channels[index].opacity;
}

fn channel_threshold(index: u32) -> f32 {
    return channels[index].threshold;
}

fn channel_empty(index: u32, unit: f32) -> bool {
    return unit < channel_threshold(index);
}

fn channel_position(index: u32, unit: f32) -> f32 {
    let channel = channels[index];
    return clamp((unit - channel.start) * channel.inverse, 0.0, 1.0);
}

fn channel_tau(index: u32, unit: f32) -> vec4<f32> {
    let channel = channels[index];
    let width = channel.palette_width;
    let position = channel_position(index, unit) * width - 0.5;
    let lower = floor(position);
    let fraction = position - lower;
    let base = u32(channel.palette_base);
    let low = base + u32(clamp(lower, 0.0, width - 1.0));
    let high = base + u32(clamp(lower + 1.0, 0.0, width - 1.0));
    return mix(palette[low], palette[high], fraction);
}

const CHANNEL_NONE: u32 = 0xffffffffu;

fn pack_channel(pack: u32, component: u32) -> u32 {
    return frame.pack_channels[pack][component];
}

fn channel_active(channel: u32) -> bool {
    return (frame.packs.x & (1u << channel)) != 0u;
}

fn pack_active(pack: u32) -> bool {
    return (frame.packs.y & (1u << pack)) != 0u;
}

fn label_mul32(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xffffu;
    let a1 = a >> 16u;
    let b0 = b & 0xffffu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 16u) + (p01 & 0xffffu) + (p10 & 0xffffu);
    let lo = (p00 & 0xffffu) | ((mid & 0xffffu) << 16u);
    let hi = p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u);
    return vec2<u32>(lo, hi);
}

fn label_mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let p00 = label_mul32(a.x, b.x);
    let p01 = label_mul32(a.x, b.y);
    let p10 = label_mul32(a.y, b.x);
    return vec2<u32>(p00.x, p00.y + p01.x + p10.x);
}

fn label_add64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let lo = a.x + b.x;
    let carry = select(0u, 1u, lo < a.x);
    return vec2<u32>(lo, a.y + b.y + carry);
}

fn label_shr64(a: vec2<u32>, count: u32) -> vec2<u32> {
    return vec2<u32>((a.x >> count) | (a.y << (32u - count)), a.y >> count);
}

fn label_identity_mix(value: vec2<u32>) -> vec2<u32> {
    var v = label_add64(value, vec2<u32>(0x7f4a7c15u, 0x9e3779b9u));
    v = label_mul64(v ^ label_shr64(v, 30u), vec2<u32>(0x1ce4e5b9u, 0xbf58476du));
    v = label_mul64(v ^ label_shr64(v, 27u), vec2<u32>(0x133111ebu, 0x94d049bbu));
    return v ^ label_shr64(v, 31u);
}

fn label_identity_srgb(identity: u32) -> vec3<f32> {
    let value = vec2<u32>(identity, 0u);
    let mixed = label_identity_mix(value);
    let stepped = label_mul64(value, vec2<u32>(0x7f4a7c15u, 0x9e3779b9u));
    let hue = f32((stepped.y >> 8u) & 0xffffffu) / 16777216.0;
    let band = f32((mixed.y >> 8u) & 0xffu) / 255.0;
    let saturation = min(0.58 + 0.26 * band, 1.0);
    let lightness = 0.46 + 0.20 * band;
    let high = select(lightness + saturation - lightness * saturation, lightness * (1.0 + saturation), lightness < 0.5);
    let low = 2.0 * lightness - high;
    let offsets = vec3<f32>(1.0 / 3.0, 0.0, -1.0 / 3.0);
    var colour = vec3<f32>(0.0);
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let position = fract(hue + offsets[axis]);
        if (position < 1.0 / 6.0) {
            colour[axis] = low + (high - low) * 6.0 * position;
        } else if (position < 0.5) {
            colour[axis] = high;
        } else if (position < 2.0 / 3.0) {
            colour[axis] = low + (high - low) * (2.0 / 3.0 - position) * 6.0;
        } else {
            colour[axis] = low;
        }
    }
    return colour;
}

fn label_linear(encoded: vec3<f32>) -> vec3<f32> {
    let low = encoded / 12.92;
    let high = pow((encoded + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, encoded <= vec3<f32>(0.04045));
}

fn label_override(index: u32, label: u32) -> vec2<f32> {
    if (label == 0u) {
        return vec2<f32>(0.0, 0.0);
    }
    let span = label_spans[index];
    var low = span.x;
    var high = span.x + span.y;
    while (low < high) {
        let middle = low + (high - low) / 2u;
        let entry = labels[middle * 3u];
        if (entry == label) {
            return vec2<f32>(bitcast<f32>(labels[middle * 3u + 1u]), f32(labels[middle * 3u + 2u]));
        }
        if (entry < label) {
            low = middle + 1u;
        } else {
            high = middle;
        }
    }
    return vec2<f32>(1.0, 0.0);
}

fn label_alpha(index: u32, label: u32) -> f32 {
    return label_override(index, label).x;
}

fn label_selected(index: u32, label: u32) -> f32 {
    return label_override(index, label).y;
}

fn label_tau(label: u32) -> f32 {
    return select(0.0, 6.907755, label != 0u);
}

fn label_colour(index: u32, label: u32) -> vec3<f32> {
    let channel = channels[index];
    if (channel.label_identity > 0.5) {
        return label_linear(label_identity_srgb(label));
    }
    let width = max(u32(channel.palette_width), 1u);
    let at = u32(channel.palette_base) + min(label, width - 1u);
    return palette[at].rgb;
}

fn channel_categorical(index: u32) -> bool {
    return channels[index].categorical > 0.5;
}

fn channel_noise(index: u32) -> vec2<f32> {
    return vec2<f32>(channels[index].noise_value, channels[index].noise_gradient);
}

fn channel_projection(index: u32) -> u32 {
    return u32(channels[index].projection);
}

fn volume_active() -> bool {
    return frame.packs.x != 0u;
}

fn region_active() -> bool {
    return frame.region_center.w > 0.5;
}

fn region_half() -> vec3<f32> {
    return vec3<f32>(
        frame.region_axis[0].w,
        frame.region_axis[1].w,
        frame.region_axis[2].w,
    );
}

fn region_local(point: vec3<f32>) -> vec3<f32> {
    let offset = point - frame.region_center.xyz;
    return vec3<f32>(
        dot(offset, frame.region_axis[0].xyz),
        dot(offset, frame.region_axis[1].xyz),
        dot(offset, frame.region_axis[2].xyz),
    );
}

fn outside_region(point: vec3<f32>) -> bool {
    if (!region_active()) {
        return false;
    }
    return any(abs(region_local(point)) > region_half());
}

fn outside_region_bounds(low: vec3<f32>, high: vec3<f32>) -> bool {
    if (!region_active()) {
        return false;
    }
    let half = region_half();
    let middle = 0.5 * (low + high);
    let extent = 0.5 * (high - low);
    let offset = middle - frame.region_center.xyz;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let direction = frame.region_axis[axis].xyz;
        let reach = dot(extent, abs(direction));
        if (abs(dot(offset, direction)) > half[axis] + reach) {
            return true;
        }
    }
    return false;
}

fn outside_region_sphere(center: vec3<f32>, radius: f32) -> bool {
    if (!region_active()) {
        return false;
    }
    let local = region_local(center);
    let half = region_half();
    let clamped = clamp(local, -half, half);
    return distance(local, clamped) > radius;
}

fn clip_active() -> bool {
    return dot(frame.clip.xyz, frame.clip.xyz) > 1.0e-6;
}

fn outside_clip(point: vec3<f32>) -> bool {
    if (!clip_active()) {
        return false;
    }
    return dot(frame.clip.xyz, point) > frame.clip.w;
}

fn clip_interval(origin: vec3<f32>, direction: vec3<f32>) -> vec2<f32> {
    if (!clip_active()) {
        return vec2<f32>(-1.0e20, 1.0e20);
    }
    let rate = dot(frame.clip.xyz, direction);
    let reach = frame.clip.w - dot(frame.clip.xyz, origin);
    if (abs(rate) < 1.0e-9) {
        if (reach < 0.0) {
            return vec2<f32>(1.0, -1.0);
        }
        return vec2<f32>(-1.0e20, 1.0e20);
    }
    let crossing = reach / rate;
    if (rate > 0.0) {
        return vec2<f32>(-1.0e20, crossing);
    }
    return vec2<f32>(crossing, 1.0e20);
}

fn slice_active() -> bool {
    return frame.slice_view.y > 0.5;
}

fn slice_crossing(origin: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    let normal = frame.slice.xyz;
    let rate = dot(normal, direction);
    if (abs(rate) < 1.0e-9) {
        return vec4<f32>(0.0);
    }
    let distance = (frame.slice.w - dot(normal, origin)) / rate;
    if (distance <= 0.0) {
        return vec4<f32>(0.0);
    }
    let point = origin + direction * distance;
    let local = volume_local(point);
    if (any(local < vec3<f32>(0.0)) || any(local > vec3<f32>(1.0))) {
        return vec4<f32>(0.0);
    }
    if (outside_region(point) || outside_clip(point)) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(point, 1.0);
}

fn outside_slice(low: vec3<f32>, high: vec3<f32>) -> bool {
    if (!slice_active()) {
        return false;
    }
    let normal = frame.slice.xyz;
    let middle = dot(normal, 0.5 * (low + high)) - frame.slice.w;
    let reach = dot(abs(normal), 0.5 * (high - low));
    let half = frame.slice_view.x;
    return middle + reach < -half || middle - reach > half;
}
