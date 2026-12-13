// KEEP frame channels palette labels bricks brick_samples atlases object_depth occupied lane_records settle_states wavefront control volume_write
enable wgpu_binding_array;
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var output: VertexOutput;
    output.clip_position = vec4<f32>(corners[index], 0.0, 1.0);
    output.ndc = corners[index];
    return output;
}

fn sample_seed(pixel: vec2<i32>) -> u32 {
    let stream = u32(frame.jitter.w + 0.5);
    let hashed = pcg2d(vec2<u32>(u32(pixel.x), u32(pixel.y)));
    return hashed.x ^ hp_mix(hashed.y) ^ hp_mix(stream);
}

fn sample_pixel(pixel: vec2<i32>) -> vec2<f32> {
    let seed = sample_seed(pixel);
    let shuffled = sample_shuffled(seed);
    return vec2<f32>(
        sz_sample(shuffled, 0u, seed ^ 0xe0aaaf76u),
        sz_sample(shuffled, 1u, seed ^ 0x94964d4eu),
    );
}

fn jitter_frame(ndc: vec2<f32>) -> vec2<f32> {
    return ndc - (frame.jitter.xy - 0.5) * 2.0 / frame.viewport.zw;
}

fn sample_phase(pixel: vec2<i32>) -> f32 {
    let seed = sample_seed(pixel);
    let shuffled = sample_shuffled(seed);
    let base = sz_sample(shuffled, 2u, seed ^ 0x8f3b7c1du);
    let roll = sz_sample(shuffled, 4u, seed ^ 0x27d4eb2fu);
    let index = frame.tag.y;
    let lattice = (f32(index) + 0.5) / (f32(index) + 1.0);
    let offset = roll / (f32(index) + 1.0);
    let folded = select(lattice + offset, lattice + offset - 1.0, lattice + offset >= 1.0);
    return fract(base + folded);
}

fn jittered(pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    let offset = sample_pixel(pixel);
    return ndc - (offset - 0.5) * 2.0 / frame.viewport.zw;
}

fn reversed_bit_owen(input: u32, seed: u32) -> u32 {
    var value = input;
    value ^= value * 0x3d20adeau;
    value += seed;
    value *= (seed >> 16u) | 1u;
    value ^= value * 0x05526c56u;
    value ^= value * 0x53a22864u;
    return value;
}

fn sz_shuffle(index: u32, seed: u32) -> u32 {
    return reverseBits(reversed_bit_owen(reverseBits(index), seed));
}

fn sz_column(dimension: u32, column: u32) -> u32 {
    let table = array<u32, 160>(
        0x80000000u, 0x40000000u, 0x20000000u, 0x10000000u,
        0x08000000u, 0x04000000u, 0x02000000u, 0x01000000u,
        0x00800000u, 0x00400000u, 0x00200000u, 0x00100000u,
        0x00080000u, 0x00040000u, 0x00020000u, 0x00010000u,
        0x00008000u, 0x00004000u, 0x00002000u, 0x00001000u,
        0x00000800u, 0x00000400u, 0x00000200u, 0x00000100u,
        0x00000080u, 0x00000040u, 0x00000020u, 0x00000010u,
        0x00000008u, 0x00000004u, 0x00000002u, 0x00000001u,
        0x80000000u, 0xc0000000u, 0xa0000000u, 0xf0000000u,
        0x88000000u, 0xcc000000u, 0xaa000000u, 0xff000000u,
        0x80800000u, 0xc0c00000u, 0xa0a00000u, 0xf0f00000u,
        0x88880000u, 0xcccc0000u, 0xaaaa0000u, 0xffff0000u,
        0x80008000u, 0xc000c000u, 0xa000a000u, 0xf000f000u,
        0x88008800u, 0xcc00cc00u, 0xaa00aa00u, 0xff00ff00u,
        0x80808080u, 0xc0c0c0c0u, 0xa0a0a0a0u, 0xf0f0f0f0u,
        0x88888888u, 0xccccccccu, 0xaaaaaaaau, 0xffffffffu,
        0x80000000u, 0x40000000u, 0x60000000u, 0xd0000000u,
        0xc8000000u, 0x84000000u, 0xb6000000u, 0x6d000000u,
        0x40800000u, 0xc0400000u, 0xd0600000u, 0xb0d00000u,
        0x84c80000u, 0x4c840000u, 0x6db60000u, 0xdb6d0000u,
        0xc0008000u, 0x80004000u, 0xb0006000u, 0x6000d000u,
        0x4c00c800u, 0xc8008400u, 0xdb00b600u, 0xb6006d00u,
        0x80c04080u, 0x4080c040u, 0x60b0d060u, 0xd060b0d0u,
        0xc84c84c8u, 0x84c84c84u, 0xb6db6db6u, 0x6db6db6du,
        0x80000000u, 0xc0000000u, 0x60000000u, 0xb0000000u,
        0xc8000000u, 0x4c000000u, 0xb6000000u, 0xdb000000u,
        0x40800000u, 0x80c00000u, 0xd0600000u, 0x60b00000u,
        0x84c80000u, 0xc84c0000u, 0x6db60000u, 0xb6db0000u,
        0xc0008000u, 0x4000c000u, 0xb0006000u, 0xd000b000u,
        0x4c00c800u, 0x84004c00u, 0xdb00b600u, 0x6d00db00u,
        0x80c04080u, 0xc04080c0u, 0x60b0d060u, 0xb0d060b0u,
        0xc84c84c8u, 0x4c84c84cu, 0xb6db6db6u, 0xdb6db6dbu,
        0x80000000u, 0x40000000u, 0x60000000u, 0xd0000000u,
        0xc8000000u, 0x24000000u, 0xb6000000u, 0x15000000u,
        0xe0800000u, 0x90400000u, 0xa8600000u, 0xf4d00000u,
        0x7ec80000u, 0x31240000u, 0x56360000u, 0x85550000u,
        0x48008000u, 0x64004000u, 0xd6006000u, 0xc500d000u,
        0x2880c800u, 0xb4402400u, 0x1e60b600u, 0xe1d01500u,
        0x9e48e080u, 0xa1649040u, 0xfe56a860u, 0x7185f4d0u,
        0x36c8fec8u, 0x55247124u, 0x80363636u, 0x40555555u,
    );
    return table[dimension * 32u + column];
}

fn sample_shuffled(seed: u32) -> u32 {
    return sz_shuffle(frame.tag.y, seed);
}

fn sz_sample(shuffled: u32, dimension: u32, seed: u32) -> f32 {
    var bits = 0u;
    for (var column = 0u; column < 32u; column += 1u) {
        bits ^= sz_column(dimension, column) & (0u - ((shuffled >> column) & 1u));
    }
    let scrambled = reverseBits(reversed_bit_owen(reverseBits(bits), seed));
    return f32(scrambled) * (1.0 / 4294967808.0);
}

const LEVEL_LIMIT: u32 = 8u;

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
    var decided = false;
    for (var rank = 0u; rank + 1u < count; rank += 1u) {
        let fine = level_violation(rank, need);
        let coarse = level_violation(rank + 1u, need);
        let hit = coarse < 1.0;
        let interpolates = fine > 1.0 && coarse < fine;
        let value = select(f32(rank), f32(rank) + log(fine) / log(fine / coarse), interpolates);
        if (!decided) {
            measure = select(f32(rank + 1u), value, hit);
            decided = hit;
        }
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

fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped * 12.92;
    let high = 1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, clamped <= vec3<f32>(0.0031308));
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped / 12.92;
    let high = pow((clamped + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, clamped <= vec3<f32>(0.04045));
}

fn aces(radiance: vec3<f32>) -> vec3<f32> {
    let toe = 0.03;
    let shoulder = 2.43;
    let offset = 0.59;
    let bias = 0.14;
    let slope = 2.51;
    return clamp(
        (radiance * (slope * radiance + toe)) / (radiance * (shoulder * radiance + offset) + bias),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

const SETTLE_BEYOND: f32 = 1.0e6;
const SETTLE_STREAM: f32 = 32.0;
const SETTLE_EVIDENCE: f32 = 8.0;

const SETTLE_LIVE: u32 = 0u;
const SETTLE_CANDIDATE: u32 = 1u;
const SETTLE_FROZEN: u32 = 2u;
const SETTLE_STATE_MASK: u32 = 3u;
const SETTLE_PROVEN: u32 = 4u;
const SETTLE_BLOCKED: u32 = 8u;

fn presented(value: vec4<f32>, exposure: f32, transparent: bool) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    if (transparent) {
        return clamp(srgb_encode(aces(straight * exposure)), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn split_error(
    first: vec4<f32>,
    second: vec4<f32>,
    exposure: f32,
    codes: f32,
    transparent: bool,
) -> f32 {
    let spread = abs(presented(first, exposure, transparent) - presented(second, exposure, transparent));
    return max(spread.x, max(spread.y, spread.z)) * codes * 0.5;
}

fn measurable(count_first: f32, count_second: f32) -> bool {
    return min(count_first, count_second) >= SETTLE_STREAM;
}

struct Gains {
    rgb: vec3<f32>,
    alpha: vec3<f32>,
}

fn presented_gains(mean: vec4<f32>, exposure: f32, transparent: bool) -> Gains {
    let coverage = clamp(mean.a, 0.0, 1.0);
    let denom = max(coverage, 1.0e-4);
    let scale = select(coverage, 1.0, transparent);
    let straight = max(mean.rgb, vec3<f32>(0.0)) / denom;
    let x = straight * exposure;
    let numerator = x * (2.51 * x + 0.03);
    let denominator = x * (2.43 * x + 0.59) + 0.14;
    let unclamped = numerator / denominator;
    let filmic = ((2.0 * 2.51 * x + 0.03) * denominator - numerator * (2.0 * 2.43 * x + 0.59))
        / (denominator * denominator);
    let aces_derivative = select(
        vec3<f32>(0.0),
        filmic,
        (mean.rgb > vec3<f32>(0.0)) & (unclamped >= vec3<f32>(0.0)) & (unclamped <= vec3<f32>(1.0)),
    );
    let filmic_clamped = clamp(unclamped, vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = filmic_clamped * scale;
    let clamped = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let srgb_derivative = select(
        vec3<f32>(12.92),
        (1.055 / 2.4) * pow(clamped, vec3<f32>(1.0 / 2.4 - 1.0)),
        clamped > vec3<f32>(0.0031308),
    );
    let rgb_gain = srgb_derivative * aces_derivative * scale * exposure / denom;
    let coverage_slope = select(0.0, 1.0, mean.a > 0.0 && mean.a < 1.0);
    let denom_slope = select(0.0, 1.0, mean.a > 1.0e-4 && mean.a < 1.0);
    let scale_slope = select(coverage_slope, 0.0, transparent);
    let alpha_gain = srgb_derivative
        * (aces_derivative * (-x / denom * denom_slope) * scale + filmic_clamped * scale_slope);
    return Gains(rgb_gain, alpha_gain);
}

fn weighted_variance(
    mean: vec4<f32>,
    square: vec4<f32>,
    cross: vec3<f32>,
    count: f32,
    exposure: f32,
    transparent: bool,
) -> vec3<f32> {
    let gains = presented_gains(mean, exposure, transparent);
    let variance_rgb = max(square.rgb - mean.rgb * mean.rgb, vec3<f32>(0.0));
    let variance_alpha = max(square.a - mean.a * mean.a, 0.0);
    let covariance = cross - mean.rgb * mean.a;
    let quadratic = gains.rgb * gains.rgb * variance_rgb
        + 2.0 * gains.rgb * gains.alpha * covariance
        + gains.alpha * gains.alpha * variance_alpha;
    return count * max(quadratic, vec3<f32>(0.0));
}

fn channel_evidence(mean: vec3<f32>, square: vec3<f32>, count: f32) -> f32 {
    let effective = select(
        vec3<f32>(0.0),
        count * mean * mean / square,
        square > vec3<f32>(0.0),
    );
    return min(effective.x, min(effective.y, effective.z));
}

fn evidenced(
    first: vec4<f32>,
    second: vec4<f32>,
    first_square: vec3<f32>,
    second_square: vec3<f32>,
    count_first: f32,
    count_second: f32,
    codes: f32,
    tolerance: f32,
) -> bool {
    let effective = min(
        channel_evidence(first.rgb, first_square, count_first),
        channel_evidence(second.rgb, second_square, count_second),
    );
    return effective >= SETTLE_EVIDENCE || (count_first + count_second) * tolerance >= 2.0 * codes;
}

fn standard_error(
    first: vec4<f32>,
    second: vec4<f32>,
    first_square: vec4<f32>,
    first_cross: vec3<f32>,
    second_square: vec4<f32>,
    second_cross: vec3<f32>,
    count_first: f32,
    count_second: f32,
    exposure: f32,
    codes: f32,
    transparent: bool,
) -> f32 {
    let total = count_first + count_second;
    if (total <= 0.0) {
        return 1.0e30;
    }
    let weighted = weighted_variance(first, first_square, first_cross, count_first, exposure, transparent)
        + weighted_variance(second, second_square, second_cross, count_second, exposure, transparent);
    let per_channel = codes * sqrt(weighted) / total;
    return max(per_channel.x, max(per_channel.y, per_channel.z));
}

const BRDF_PI: f32 = 3.14159265358979;
const BRDF_DIELECTRIC: vec3<f32> = vec3<f32>(0.04);
const BRDF_ROUGHNESS_FLOOR: f32 = 0.04;
const ENVIRONMENT_UP: vec3<f32> = vec3<f32>(0.0, -1.0, 0.0);

fn brdf_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let alpha = max(roughness * roughness, BRDF_ROUGHNESS_FLOOR * BRDF_ROUGHNESS_FLOOR);
    let alpha2 = alpha * alpha;
    let denominator = n_dot_h * n_dot_h * (alpha2 - 1.0) + 1.0;
    return alpha2 / max(BRDF_PI * denominator * denominator, 1.0e-6);
}

fn brdf_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    let k = (roughness + 1.0) * (roughness + 1.0) / 8.0;
    let view = n_dot_v / (n_dot_v * (1.0 - k) + k);
    let light = n_dot_l / (n_dot_l * (1.0 - k) + k);
    return view * light;
}

fn brdf_fresnel(cosine: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cosine, 0.0, 1.0), 5.0);
}

fn scene_environment(direction: vec3<f32>) -> vec3<f32> {
    let up = clamp(dot(direction, ENVIRONMENT_UP), -1.0, 1.0);
    let sky = mix(
        vec3<f32>(0.32, 0.36, 0.44),
        vec3<f32>(0.78, 0.86, 1.00),
        smoothstep(0.0, 0.75, up),
    );
    let ground = mix(
        vec3<f32>(0.26, 0.24, 0.22),
        vec3<f32>(0.12, 0.12, 0.12),
        smoothstep(0.0, -0.7, up),
    );
    return select(ground, sky, up > 0.0);
}

fn shade_surface(
    albedo: vec3<f32>,
    roughness: f32,
    metallic: f32,
    normal: vec3<f32>,
    view: vec3<f32>,
    light: vec3<f32>,
    visibility: f32,
    ambient: f32,
    diffuse: f32,
    occlusion: f32,
    normal_spread: f32,
) -> vec3<f32> {
    let spread = max(normal_spread, 0.0);
    let effective = select(sqrt(roughness * roughness + spread), roughness, spread <= 0.0);
    let r = clamp(effective, BRDF_ROUGHNESS_FLOOR, 1.0);
    let m = clamp(metallic, 0.0, 1.0);
    let f0 = mix(BRDF_DIELECTRIC, albedo, m);
    let n_dot_v = max(dot(normal, view), 1.0e-4);
    let cosine = max(dot(normal, light), 0.0);
    let half_vector = normalize(light + view);
    let n_dot_h = max(dot(normal, half_vector), 0.0);
    let v_dot_h = max(dot(view, half_vector), 0.0);
    let fresnel = brdf_fresnel(v_dot_h, f0);
    let specular = brdf_ggx(n_dot_h, r) * brdf_smith(n_dot_v, cosine, r) * fresnel
        / max(4.0 * n_dot_v * cosine, 1.0e-4);
    let diffuse_weight = (vec3<f32>(1.0) - fresnel) * (1.0 - m);
    let direct = (diffuse_weight * albedo + specular) * cosine * diffuse * visibility;
    let mirror = reflect(-view, normal);
    let reflected = mix(scene_environment(normal), scene_environment(mirror), 1.0 - r);
    let environment = ambient
        * clamp(occlusion, 0.0, 1.0)
        * (diffuse_weight * albedo * scene_environment(normal) + reflected * fresnel);
    return direct + environment;
}

const PROJECTION_MAXIMUM: u32 = 0u;
const PROJECTION_BLEND: u32 = 1u;
const PROJECTION_SHADING: u32 = 2u;

const LABEL_ISOVALUE: f32 = 0.5;

const VOLUME_ROUGHNESS: f32 = 0.42;

fn project_colour(channel: u32, value: f32) -> vec3<f32> {
    var color = channel_tau(channel, value).rgb;
    if (channel_categorical(channel) && label_selected(channel, value) > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn project_alpha(channel: u32, value: f32) -> f32 {
    return clamp((1.0 - exp(-channel_tau(channel, value).a)) * channel_opacity(channel), 0.0, 1.0);
}

fn project_step_alpha(channel: u32, value: f32, advance: f32) -> f32 {
    return clamp(
        1.0 - exp(-channel_tau(channel, value).a * channel_opacity(channel) * advance),
        0.0,
        1.0,
    );
}

fn project_shaded(albedo: vec3<f32>, normal: vec3<f32>, position: vec3<f32>, normal_spread: f32) -> vec3<f32> {
    let view = view_direction(position);
    let facing = select(normal, -normal, dot(normal, view) < 0.0);
    return shade_surface(
        albedo,
        VOLUME_ROUGHNESS,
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

const UNREACHED_DEPTH: f32 = 1.0;
const NORMAL_REACH: f32 = 0.5;
const SURFACE_SCALE: i32 = 2;
const SURFACE_VOLUME: f32 = 1.0;
const SURFACE_OBJECT: f32 = 2.0;

struct Surface {
    depth: f32,
    normal: vec3<f32>,
    known: bool,
}

fn empty_surface() -> Surface {
    return Surface(UNREACHED_DEPTH, vec3<f32>(0.0), false);
}

fn nearest_surface(first: Surface, second: Surface) -> Surface {
    if (!second.known) {
        return first;
    }
    if (!first.known) {
        return second;
    }
    if (second.depth < first.depth) {
        return second;
    }
    return first;
}

const BRICK_SIDE: f32 = 32;
const PADDED_TEXEL: u32 = 34u;
const LEVEL_UNION_WIDTH: f32 = 1;
const LEVEL_MARGIN: f32 = 1;
const PADDED_SIDE: f32 = 34.0;
const HOLLOW: u32 = 2u;
const NO_SLOT: u32 = 0xffffffffu;

struct BrickRecord {
    slot: u32,
    flags: u32,
    time: u32,
    content: u32,
}

struct BrickTap {
    slot: u32,
    base: vec3<f32>,
}

fn brick_holds(record: BrickRecord) -> bool {
    return record.time == frame.tag.x && record.content == frame.tag.w;
}

fn brick_hollow(record: BrickRecord) -> bool {
    return brick_holds(record) && record.slot == 0u && (record.flags & HOLLOW) != 0u;
}

fn brick_slot(record: BrickRecord) -> u32 {
    return select(0u, record.slot, brick_holds(record));
}

fn brick_of(grid: vec3<u32>, dims: vec3<f32>, voxel: vec3<f32>) -> vec3<u32> {
    let cell = floor(clamp(voxel, vec3<f32>(0.0), dims) / BRICK_SIDE);
    let last = vec3<f32>(grid) - vec3<f32>(1.0);
    return vec3<u32>(clamp(cell, vec3<f32>(0.0), last));
}

fn brick_origin(cell: vec3<u32>) -> vec3<f32> {
    return vec3<f32>(cell) * BRICK_SIDE;
}

fn brick_index(grid: vec3<u32>, cell: vec3<u32>) -> u32 {
    return cell.x + grid.x * (cell.y + grid.y * cell.z);
}

fn slot_cell(slot: u32) -> vec3<u32> {
    let layer = slot / (frame.atlas.x * frame.atlas.y);
    let remainder = slot % (frame.atlas.x * frame.atlas.y);
    return vec3<u32>(remainder % frame.atlas.x, remainder / frame.atlas.x, layer);
}

fn brick_tap(slot: u32, base: vec3<f32>) -> BrickTap {
    return BrickTap(slot, base);
}


fn tap_local(tap: BrickTap, voxel: vec3<f32>) -> vec3<f32> {
    return clamp(voxel, tap.base, tap.base + vec3<f32>(BRICK_SIDE)) - tap.base;
}

@group(1) @binding(0) var<storage, read> bricks: array<BrickRecord>;
@group(1) @binding(1) var<storage, read_write> brick_samples: array<atomic<u32>>;
@group(2) @binding(0) var atlases: binding_array<texture_3d<f32>, PACK_LIMIT>;
@group(2) @binding(1) var atlas_sampler: sampler;

const LEVEL_EXIT: f32 = 1.0e20;

const SPOT_NONE: u32 = 0u;
const SPOT_EMPTY: u32 = 1u;
const SPOT_DATA: u32 = 2u;

struct Spot {
    tap: BrickTap,
    scale: vec3<f32>,
    shift: vec3<f32>,
    kind: u32,
    hit: u32,
}

struct VoxelRay {
    start: vec3<f32>,
    rate: vec3<f32>,
}

fn voxel_ray(origin: vec3<f32>, direction: vec3<f32>) -> VoxelRay {
    let dims = frame.dims.xyz;
    return VoxelRay(volume_local(origin) * dims, volume_rate(direction) * dims);
}

fn voxel_at(ray: VoxelRay, t: f32) -> vec3<f32> {
    return ray.start + ray.rate * t;
}

fn volume_record(index: u32) -> BrickRecord {
    return bricks[index];
}

fn spot_data(rank: u32, voxel: vec3<f32>) -> Spot {
    let field = level_field(rank);
    let position = level_position(field, voxel);
    if (any(position < vec3<f32>(0.0)) || any(position >= field.dims.xyz)) {
        return Spot(brick_tap(NO_SLOT, brick_origin(vec3<u32>(0u))), field.scale.xyz, field.shift.xyz, SPOT_NONE, field.grid.w);
    }
    let cell = brick_of(field.grid.xyz, field.dims.xyz, position);
    let record_index = field.grid.w + brick_index(field.grid.xyz, cell);
    let record = volume_record(record_index);
    let slot = brick_slot(record);
    let base = brick_origin(cell);
    if (slot != 0u) {
        return Spot(brick_tap(slot - 1u, base), field.scale.xyz, field.shift.xyz, SPOT_DATA, record_index);
    }
    if (brick_hollow(record)) {
        return Spot(brick_tap(NO_SLOT, base), field.scale.xyz, field.shift.xyz, SPOT_EMPTY, record_index);
    }
    return Spot(brick_tap(NO_SLOT, base), field.scale.xyz, field.shift.xyz, SPOT_NONE, record_index);
}

fn volume_spot(voxel: vec3<f32>, floor: u32) -> Spot {
    let count = window_count();
    let ideal = min(floor, count - 1u);
    var spot = spot_data(ideal, voxel);
    var found = spot.kind != SPOT_NONE;
    for (var order = 1u; order < count; order += 1u) {
        let upper = ideal + order;
        let lower = i32(ideal) - i32(order);
        var rank = count;
        if (upper < count) {
            rank = upper;
        } else if (lower >= 0) {
            rank = u32(lower);
        }
        if (rank < count) {
            let candidate = spot_data(rank, voxel);
            if (!found && candidate.kind != SPOT_NONE) {
                spot = candidate;
                found = true;
            }
        }
    }
    if (!found) {
        return spot_data(0u, voxel);
    }
    sampled_count(spot.hit);
    return spot;
}

fn sampled_count(hit: u32) {
    if (frame.window.z != 0u) {
        atomicAdd(&brick_samples[hit], 1u);
    }
}

fn spot_local(spot: Spot, voxel: vec3<f32>) -> vec3<f32> {
    return tap_local(spot.tap, voxel * spot.scale + spot.shift);
}

fn spot_box(spot: Spot) -> array<vec3<f32>, 2> {
    let low = (spot.tap.base - spot.shift) / spot.scale;
    return array<vec3<f32>, 2>(low, low + vec3<f32>(BRICK_SIDE) / spot.scale);
}

fn spot_cell_box(spot: Spot, voxel: vec3<f32>) -> array<vec3<f32>, 2> {
    let local = clamp(voxel * spot.scale + spot.shift, spot.tap.base, spot.tap.base + vec3<f32>(BRICK_SIDE));
    let coord = cell_coord(local - spot.tap.base);
    let low = spot.tap.base + vec3<f32>(coord) * CELL_SIDE;
    let high = min(low + vec3<f32>(CELL_SIDE), spot.tap.base + vec3<f32>(BRICK_SIDE));
    return array<vec3<f32>, 2>((low - spot.shift) / spot.scale, (high - spot.shift) / spot.scale);
}

fn box_reach(ray: VoxelRay, low: vec3<f32>, high: vec3<f32>) -> f32 {
    var reach = LEVEL_EXIT;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let step = ray.rate[axis];
        if (abs(step) > 1.0e-9) {
            let far = select(low[axis], high[axis], step > 0.0);
            reach = min(reach, (far - ray.start[axis]) / step);
        }
    }
    return reach;
}

fn box_span(low: vec3<f32>, high: vec3<f32>, voxel: vec3<f32>, rate: vec3<f32>) -> f32 {
    var span = LEVEL_EXIT;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let step = rate[axis];
        if (abs(step) > 1.0e-9) {
            let far = select(low[axis], high[axis], step > 0.0);
            span = min(span, (far - voxel[axis]) / step);
        }
    }
    return span;
}

fn cell_coord(local: vec3<f32>) -> vec3<u32> {
    return vec3<u32>(
        clamp(
            floor(local / CELL_SIDE),
            vec3<f32>(0.0),
            vec3<f32>(f32(CELL_GRID) - 1.0),
        ),
    );
}

fn cell_index(cell: vec3<u32>) -> u32 {
    return cell.x + CELL_GRID * (cell.y + CELL_GRID * cell.z);
}

struct Corners {
    x00: vec4<f32>,
    x10: vec4<f32>,
    x01: vec4<f32>,
    x11: vec4<f32>,
    y00: vec4<f32>,
    y10: vec4<f32>,
    y01: vec4<f32>,
    y11: vec4<f32>,
    weight: vec3<f32>,
}

fn weight_of(weight: vec3<f32>, index: u32) -> f32 {
    let along = select(1.0 - weight.x, weight.x, (index & 1u) != 0u);
    let across = select(1.0 - weight.y, weight.y, (index & 2u) != 0u);
    let through = select(1.0 - weight.z, weight.z, (index & 4u) != 0u);
    return along * across * through;
}

fn tap_corners(pack: u32, tap: BrickTap, local: vec3<f32>) -> Corners {
    let p = local - vec3<f32>(0.5);
    let base = clamp(vec3<i32>(floor(p)), vec3<i32>(-1), vec3<i32>(i32(BRICK_SIDE) - 1));
    let weight = clamp(p - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    let atlas = atlases[pack];
    return Corners(
        textureLoad(atlas, low, 0),
        textureLoad(atlas, low + vec3<u32>(1u, 0u, 0u), 0),
        textureLoad(atlas, low + vec3<u32>(0u, 1u, 0u), 0),
        textureLoad(atlas, low + vec3<u32>(1u, 1u, 0u), 0),
        textureLoad(atlas, low + vec3<u32>(0u, 0u, 1u), 0),
        textureLoad(atlas, low + vec3<u32>(1u, 0u, 1u), 0),
        textureLoad(atlas, low + vec3<u32>(0u, 1u, 1u), 0),
        textureLoad(atlas, low + vec3<u32>(1u, 1u, 1u), 0),
        weight,
    );
}

fn empty_corners() -> Corners {
    return Corners(
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec4<f32>(0.0),
        vec3<f32>(0.0),
    );
}

fn corners_blend(corners: Corners) -> vec4<f32> {
    let weight = corners.weight;
    let near = mix(
        mix(corners.x00, corners.x10, weight.x),
        mix(corners.x01, corners.x11, weight.x),
        weight.y,
    );
    let far = mix(
        mix(corners.y00, corners.y10, weight.x),
        mix(corners.y01, corners.y11, weight.x),
        weight.y,
    );
    return mix(near, far, weight.z);
}

fn corners_presence(corners: Corners, channel: u32, component: u32) -> vec4<f32> {
    let x00 = channel_present(channel, corners.x00[component]);
    let x10 = channel_present(channel, corners.x10[component]);
    let x01 = channel_present(channel, corners.x01[component]);
    let x11 = channel_present(channel, corners.x11[component]);
    let y00 = channel_present(channel, corners.y00[component]);
    let y10 = channel_present(channel, corners.y10[component]);
    let y01 = channel_present(channel, corners.y01[component]);
    let y11 = channel_present(channel, corners.y11[component]);
    let weight = corners.weight;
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
    let coverage = mix(
        mix(mix(x00, x10, weight.x), mix(x01, x11, weight.x), weight.y),
        mix(mix(y00, y10, weight.x), mix(y01, y11, weight.x), weight.y),
        weight.z,
    );
    return vec4<f32>(along, across, through, coverage);
}

fn corners_label(corners: Corners, channel: u32, component: u32) -> f32 {
    let values = array<vec4<f32>, 8>(
        corners.x00,
        corners.x10,
        corners.x01,
        corners.x11,
        corners.y00,
        corners.y10,
        corners.y01,
        corners.y11,
    );
    var best = -1.0;
    var held = 0.0;
    for (var index = 0u; index < 8u; index += 1u) {
        let value = values[index][component];
        if (channel_present(channel, value) <= 0.0) {
            continue;
        }
        let weight = weight_of(corners.weight, index);
        if (weight <= held) {
            continue;
        }
        held = weight;
        best = value;
    }
    return best;
}

fn spot_corners(pack: u32, spot: Spot, voxel: vec3<f32>) -> Corners {
    if (spot.kind != SPOT_DATA) {
        return empty_corners();
    }
    return tap_corners(pack, spot.tap, spot_local(spot, voxel));
}

fn spot_blend(pack: u32, spot: Spot, voxel: vec3<f32>) -> vec4<f32> {
    if (spot.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    return corners_blend(tap_corners(pack, spot.tap, spot_local(spot, voxel)));
}

const CELL_SIDE: f32 = 8;
const CELL_GRID: u32 = 4u;
const OCCUPANCY_COLUMN: u32 = 65u;
const OCCUPANCY_UNIT: f32 = 0.000015259022;
@group(4) @binding(0) var<storage, read> occupied: array<u32>;

fn occupancy_pair(slot: u32, channel: u32, word: u32) -> vec2<u32> {
    let base = slot * u32(frame.occupancy.y + 0.5) + channel * OCCUPANCY_COLUMN + word;
    let packed = occupied[base];
    return vec2<u32>(packed & 0xffffu, packed >> 16u);
}

fn channel_empty_range(channel: u32, range: vec2<u32>) -> bool {
    let row = channels[channel];
    if (row.categorical > 0.5 || row.inverse <= 0.0 || row.opacity <= 0.0) {
        return false;
    }
    let width = row.palette_width;
    let low = clamp((f32(range.x) * OCCUPANCY_UNIT - row.start) * row.inverse, 0.0, 1.0) * width - 2.0;
    let high = clamp((f32(range.y) * OCCUPANCY_UNIT - row.start) * row.inverse, 0.0, 1.0) * width + 1.0;
    if (low >= high) {
        return false;
    }
    return low >= row.reserved_a && high <= row.reserved_b;
}

fn spot_empty_range(spot: Spot, word: u32) -> bool {
    if (spot.kind != SPOT_DATA) {
        return false;
    }
    var empty = true;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        let channels_in_pack = frame.pack_channels[pack];
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = channels_in_pack[component];
            let live = pack_active(pack) && channel != CHANNEL_NONE && channel_active(channel);
            let range = occupancy_pair(
                spot.tap.slot,
                select(0u, channel, live),
                word,
            );
            let row_empty = range.x <= range.y && channel_empty_range(select(0u, channel, live), range);
            empty = empty && (!live || row_empty);
        }
    }
    return empty;
}

fn occupied_brick(spot: Spot) -> bool {
    return !spot_empty_range(spot, 0u);
}

fn occupied_cell(spot: Spot, cell: u32) -> bool {
    return !spot_empty_range(spot, 1u + cell);
}

const WALK_EPSILON: f32 = 1.0e-6;
const WALK_TIE: f32 = 1.0e-3;

struct Walk {
    ray: VoxelRay,
    spot: Spot,
    rank: u32,
    stride: f32,
    exit: f32,
}

fn inside_volume(voxel: vec3<f32>) -> bool {
    let dims = frame.dims.xyz;
    let slack = max(dims * 1.0e-5, vec3<f32>(1.0e-4));
    return all(voxel >= -slack) && all(voxel <= dims + slack);
}

fn walk_exit(ray: VoxelRay, spot: Spot) -> f32 {
    let box = spot_box(spot);
    return box_reach(ray, box[0], box[1]);
}

fn walk_stride(scale: vec3<f32>, rate: vec3<f32>) -> f32 {
    let density = dot(abs(rate), scale);
    return frame.march.w / max(density, 1.0e-9);
}

fn walk_open(ray: VoxelRay, pixel: vec2<i32>, direction: vec3<f32>, begin: f32, finish: f32) -> Walk {
    let base = voxel_at(ray, begin);
    let magnitude = max(length(base), 1.0);
    let tie = max(WALK_TIE, magnitude * 5.0e-7) / max(length(ray.rate), 1.0e-9);
    let entry = voxel_at(ray, begin + tie);
    let measure = level_measure(entry, direction);
    let coin = level_coin(sample_seed(pixel), entry);
    let rank = level_rank(measure, coin);
    let spot = volume_spot(entry, rank);
    let reach = walk_exit(ray, spot);
    let step = begin + max(begin, 1.0) * WALK_EPSILON;
    return Walk(
        ray,
        spot,
        rank,
        walk_stride(spot.scale, ray.rate),
        min(max(reach, step), finish),
    );
}

fn walk_voxel(walk: Walk, t: f32) -> vec3<f32> {
    return voxel_at(walk.ray, t);
}

fn cell_span(spot: Spot, voxel: vec3<f32>, rate: vec3<f32>) -> f32 {
    let box = spot_cell_box(spot, voxel);
    return box_span(box[0], box[1], voxel, rate);
}

@group(3) @binding(0) var object_depth: texture_depth_2d;

const EMPTY_DISTANCE: f32 = 1.0e19;

struct Resolution {
    origin: vec3<f32>,
    direction: vec3<f32>,
    start: f32,
    exit: f32,
}

fn object_distance(origin: vec3<f32>, depth: f32, ndc: vec2<f32>) -> f32 {
    if (depth >= 1.0) {
        return EMPTY_DISTANCE;
    }
    return length(unproject(vec3<f32>(ndc, depth)) - origin);
}

fn scene_pixel(ndc: vec2<f32>) -> vec2<i32> {
    let size = vec2<f32>(textureDimensions(object_depth));
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return vec2<i32>(uv * size);
}

fn region_interval(origin: vec3<f32>, direction: vec3<f32>) -> vec2<f32> {
    if (!region_active()) {
        return vec2<f32>(-1.0e20, 1.0e20);
    }
    let offset = origin - frame.region_center.xyz;
    var entry = -1.0e20;
    var exit = 1.0e20;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let unit = frame.region_axis[axis].xyz;
        let half = frame.region_axis[axis].w;
        let start = dot(offset, unit);
        let step = dot(direction, unit);
        if (abs(step) < 1.0e-9) {
            if (abs(start) > half) {
                return vec2<f32>(1.0, -1.0);
            }
        } else {
            let inverse = 1.0 / step;
            let first = (-half - start) * inverse;
            let second = (half - start) * inverse;
            entry = max(entry, min(first, second));
            exit = min(exit, max(first, second));
        }
    }
    return vec2<f32>(entry, exit);
}

fn volume_interval(local_eye: vec3<f32>, local_direction: vec3<f32>) -> vec2<f32> {
    var entry = -1.0e20;
    var exit = 1.0e20;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let step = local_direction[axis];
        let start = local_eye[axis];
        if (abs(step) < 1.0e-9) {
            if (start < 0.0 || start > 1.0) {
                return vec2<f32>(1.0, -1.0);
            }
            continue;
        }
        let inverse = 1.0 / step;
        let first = -start * inverse;
        let second = (1.0 - start) * inverse;
        entry = max(entry, min(first, second));
        exit = min(exit, max(first, second));
    }
    return vec2<f32>(entry, exit);
}

fn resolve(pixel: vec2<i32>, ndc: vec2<f32>, lens: vec4<f32>) -> Resolution {
    let ray = camera_ray(ndc, lens);
    let origin = ray.origin;
    let direction = ray.direction;
    let interval = volume_interval(volume_local(origin), volume_rate(direction));
    let object = object_distance(origin, textureLoad(object_depth, pixel, 0), ndc);
    let region = region_interval(origin, direction);
    let plane = clip_interval(origin, direction);
    let clip = vec2<f32>(max(region.x, plane.x), min(region.y, plane.y));
    let exit = min(interval.y, min(object, clip.y));
    let start = max(max(interval.x, 0.0), clip.x);
    return Resolution(origin, direction, start, exit);
}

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
    var shaded = true;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        let live = channel_active(channel);
        let shading = channel_projection(channel) == PROJECTION_SHADING;
        let filled = lane_state[channel].a > 0.0;
        shaded = shaded && (!live || (shading && filled));
    }
    return shaded;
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




fn march_volume(pixel: vec2<i32>, resolution: Resolution, phase: f32) -> March {
    var march: March;
    march.depth = UNREACHED_DEPTH;
    march.row = NO_ROW;
    march.traversed = false;
    march.proven = false;
    let begin = resolution.start;
    let finish = resolution.exit;
    if (finish <= begin) {
        march.traversed = true;
        march.proven = true;
        return march;
    }
    let origin = resolution.origin;
    let direction = resolution.direction;
    let ray = voxel_ray(origin, direction);
    var walk = walk_open(ray, pixel, direction, begin, finish);
    var cursor = begin + clamp(phase, 0.0, 1.0) * walk.stride;
    var edge = begin;
    var samples = 0u;
    var iterations = 0u;
    var proven = true;
    var held = 0xffffffffu;
    var occupied = true;
    var live = cursor < finish && inside_volume(walk_voxel(walk, cursor));
    for (var iteration = 0u; iteration < frame.bounds.y; iteration += 1u) {
        if (live) {
            iterations += 1u;
            if (cursor >= walk.exit) {
                walk = walk_open(ray, pixel, direction, cursor, finish);
                held = 0xffffffffu;
                occupied = true;
            } else if (walk.spot.kind != SPOT_DATA || !occupied_brick(walk.spot)) {
                proven = proven && walk.spot.kind != SPOT_NONE;
                cursor = walk.exit;
            } else {
                let voxel = walk_voxel(walk, cursor);
                let local = spot_local(walk.spot, voxel);
                let cell = cell_index(cell_coord(local));
                if (cell != held) {
                    held = cell;
                    occupied = occupied_cell(walk.spot, cell);
                }
                if (!occupied) {
                    let span = cell_span(walk.spot, voxel, walk.ray.rate);
                    proven = proven && walk.stride <= span;
                    cursor = min(cursor + max(span, walk.stride), walk.exit);
                } else {
                    proven = false;
                    let stride = walk.stride;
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
                    cursor = cursor + stride;
                    samples += 1u;
                }
            }
            live = cursor < finish
                && samples < frame.bounds.w
                && inside_volume(walk_voxel(walk, cursor))
                && !lanes_shaded();
        }
    }
    march.traversed = samples < frame.bounds.w && iterations < frame.bounds.y;
    march.proven = proven && march.traversed;
    return march;
}

struct Control {
    x: u32,
    y: u32,
    z: u32,
    count: u32,
    mode: u32,
    draw_vertices: u32,
    draw_instances: u32,
    draw_first: u32,
    draw_base: u32,
}

const CONTROL_IDENTITY: u32 = 0u;

const CONTROL_COMPACTED: u32 = 1u;

fn wavefront_slot(serial: u32) -> u32 {
    if (control.mode == CONTROL_IDENTITY) {
        return serial;
    }
    return wavefront[serial];
}

const MARCH_TILE: u32 = 64u;

const GROUP_LIMIT: u32 = 65535u;

const FREEZE_TILE: u32 = 16u;

fn wavefront_pixel_count() -> u32 {
    return u32(frame.viewport.z + 0.5) * u32(frame.viewport.w + 0.5);
}

fn wavefront_width() -> u32 {
    return u32(frame.viewport.z + 0.5);
}

fn wavefront_height() -> u32 {
    return u32(frame.viewport.w + 0.5);
}

fn wavefront_pixel(slot: u32) -> vec2<i32> {
    let width = wavefront_width();
    let local = vec2<u32>(slot % width, slot / width);
    return vec2<i32>(frame.viewport.xy + vec2<f32>(local));
}

fn freeze_tile_count_x() -> u32 {
    return (wavefront_width() + FREEZE_TILE - 1u) / FREEZE_TILE;
}

fn freeze_tile_count() -> u32 {
    let across = freeze_tile_count_x();
    let down = (wavefront_height() + FREEZE_TILE - 1u) / FREEZE_TILE;
    return across * down;
}

fn freeze_tile_index(slot: u32) -> u32 {
    let width = wavefront_width();
    let local = vec2<u32>(slot % width, slot / width);
    let tile = local / vec2<u32>(FREEZE_TILE);
    return tile.y * freeze_tile_count_x() + tile.x;
}

fn freeze_tile_capacity(tile: u32) -> u32 {
    let across = freeze_tile_count_x();
    let at = vec2<u32>(tile % across, tile / across) * FREEZE_TILE;
    let width = min(FREEZE_TILE, wavefront_width() - at.x);
    let height = min(FREEZE_TILE, wavefront_height() - at.y);
    return width * height;
}

@group(6) @binding(0) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(6) @binding(1) var<storage, read> wavefront: array<u32>;
@group(6) @binding(2) var<storage, read> control: Control;
@group(6) @binding(3) var volume_write: texture_storage_2d<r32float, write>;

fn base_ndc(pixel: vec2<i32>) -> vec2<f32> {
    let local = (vec2<f32>(pixel) - frame.viewport.xy + vec2<f32>(0.5, 0.5)) / frame.viewport.zw;
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * MARCH_TILE;
    if (frame.bounds.x == 981u) {
        for (var serial = id.x; serial < control.count; serial = serial + stride) {
            let slot = wavefront_slot(serial);
            let pixel = wavefront_pixel(slot);
            reset_lanes();
            let ndc = jittered(pixel, base_ndc(pixel));
            let resolution = resolve(pixel, ndc, frame.lens);
            let ray = voxel_ray(resolution.origin, resolution.direction);
            let entry = voxel_at(ray, resolution.start);
            let measure = level_measure(entry, resolution.direction);
            let count = window_count();
            let ideal = min(u32(floor(measure)), count - 1u);
            var touched = 0u;
            for (var order = 0u; order < 4u; order += 1u) {
                let rank = min(ideal + order, count - 1u);
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            for (var order = 0u; order < 4u; order += 1u) {
                let rank = min(select(0u, ideal - order, ideal >= order), count - 1u);
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            lane_state[0] = vec4<f32>(f32(touched) + measure * 0.0);
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
    if (frame.bounds.x == 982u) {
        for (var serial = id.x; serial < control.count; serial = serial + stride) {
            let slot = wavefront_slot(serial);
            let pixel = wavefront_pixel(slot);
            reset_lanes();
            let ndc = jittered(pixel, base_ndc(pixel));
            let resolution = resolve(pixel, ndc, frame.lens);
            let ray = voxel_ray(resolution.origin, resolution.direction);
            let entry = voxel_at(ray, resolution.start);
            let measure = level_measure(entry, resolution.direction);
            let count = window_count();
            let ideal = min(u32(floor(measure)), count - 1u);
            var touched = 0u;
            for (var rank = ideal; rank < count; rank += 1u) {
                let probe_field = level_field(rank);
                touched = touched + probe_field.grid.w;
            }
            for (var rank = ideal; rank > 0u; rank -= 1u) {
                let probe_field = level_field(rank - 1u);
                touched = touched + probe_field.grid.w;
            }
            lane_state[0] = vec4<f32>(f32(touched) + measure * 0.0);
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let slot = wavefront_slot(serial);
        let pixel = wavefront_pixel(slot);
        reset_lanes();
        let ndc = jittered(pixel, base_ndc(pixel));
        let resolution = resolve(pixel, ndc, frame.lens);
        let march = march_volume(pixel, resolution, sample_phase(pixel));
        store_lanes(pixel);
        textureStore(volume_write, pixel, vec4<f32>(march.depth, 0.0, 0.0, 0.0));
        if (march.proven) {
            atomicOr(&settle_states[slot], SETTLE_PROVEN);
        } else {
            atomicOr(&settle_states[slot], SETTLE_BLOCKED);
        }
    }
}
