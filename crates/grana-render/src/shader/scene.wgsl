const LEVEL_LIMIT: u32 = 16u;

const PACK: u32 = 4u;

const CHANNEL_LIMIT: u32 = 16u;

const PACK_LIMIT: u32 = CHANNEL_LIMIT;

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
    bounds: vec4<u32>,
    packs: vec4<u32>,
    levels: array<LevelField, LEVEL_LIMIT>,
    window: vec4<u32>,
    lane: vec4<u32>,
    settle: vec4<f32>,
    flags: vec4<f32>,
    pack_channels: array<vec4<u32>, PACK_LIMIT>,
}

struct ChannelData {
    opacity: f32,
    start: f32,
    inverse: f32,
    threshold: f32,
    projection: f32,
    categorical: f32,
    value_min: f32,
    value_span: f32,
    label_base: f32,
    label_span: f32,
    palette_base: f32,
    palette_width: f32,
    noise_value: f32,
    noise_gradient: f32,
    reserved_a: f32,
    reserved_b: f32,
}

@group(0) @binding(0) var<uniform> frame: FrameData;
@group(0) @binding(2) var<storage, read> channels: array<ChannelData>;
@group(0) @binding(4) var<storage, read> palette: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read> labels: array<vec2<f32>>;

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

fn level_coin(seed: u32, entry: vec3<f32>) -> f32 {
    let cell = vec3<u32>(max(floor(entry / 32.0), vec3<f32>(0.0)));
    let key = cell.x * 73856093u ^ cell.y * 19349663u ^ cell.z * 83492791u;
    let stable = seed ^ hp_mix(u32(frame.jitter.w + 0.5));
    return sz_sample(sample_shuffled(stable), 3u, hp_mix(stable ^ key) ^ 0x2c9277b5u);
}

fn level_rank(measure: f32, coin: f32) -> u32 {
    return u32(clamp(floor(measure + coin * LEVEL_UNION_WIDTH), 0.0, f32(window_count()) - 0.5));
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

fn lane_stride() -> u32 {
    return frame.lane.x;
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

fn channel_present(index: u32, unit: f32) -> f32 {
    let background = u32(channels[index].label_base);
    return select(1.0, 0.0, label_index(index, unit) == background);
}

fn label_index(index: u32, unit: f32) -> u32 {
    let channel = channels[index];
    let value = round(unit * channel.value_span + channel.value_min);
    let span = u32(channel.label_span);
    let base = u32(channel.label_base);
    return base + u32(clamp(value, 0.0, f32(span - 1u)));
}

fn label_alpha(index: u32, unit: f32) -> f32 {
    return labels[label_index(index, unit)].x;
}

fn label_selected(index: u32, unit: f32) -> f32 {
    return labels[label_index(index, unit)].y;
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
