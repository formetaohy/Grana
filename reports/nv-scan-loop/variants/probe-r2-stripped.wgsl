// stripped by nv-scan-loop strip
// KEEP channels control frame labels lane_records object_depth palette settle_states volume_write wavefront
// KEEP frame channels palette labels bricks brick_samples atlases object_depth occupied lane_records settle_states wavefront control volume_write
enable wgpu_binding_array;
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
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



fn channel_opacity(index: u32) -> f32 {
    return channels[index].opacity;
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


fn channel_active(channel: u32) -> bool {
    return (frame.packs.x & (1u << channel)) != 0u;
}



fn label_index(index: u32, unit: f32) -> u32 {
    let channel = channels[index];
    let value = round(unit * channel.value_span + channel.value_min);
    let span = u32(channel.label_span);
    let base = u32(channel.label_base);
    return base + u32(clamp(value, 0.0, f32(span - 1u)));
}


fn label_selected(index: u32, unit: f32) -> f32 {
    return labels[label_index(index, unit)].y;
}

fn channel_categorical(index: u32) -> bool {
    return channels[index].categorical > 0.5;
}


fn channel_projection(index: u32) -> u32 {
    return u32(channels[index].projection);
}


fn region_active() -> bool {
    return frame.region_center.w > 0.5;
}






fn clip_active() -> bool {
    return dot(frame.clip.xyz, frame.clip.xyz) > 1.0e-6;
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







const SETTLE_BEYOND: f32 = 1.0e6;
const SETTLE_STREAM: f32 = 32.0;
const SETTLE_EVIDENCE: f32 = 8.0;

const SETTLE_LIVE: u32 = 0u;
const SETTLE_CANDIDATE: u32 = 1u;
const SETTLE_FROZEN: u32 = 2u;
const SETTLE_STATE_MASK: u32 = 3u;
const SETTLE_PROVEN: u32 = 4u;
const SETTLE_BLOCKED: u32 = 8u;




struct Gains {
    rgb: vec3<f32>,
    alpha: vec3<f32>,
}






const BRDF_PI: f32 = 3.14159265358979;
const BRDF_DIELECTRIC: vec3<f32> = vec3<f32>(0.04);
const BRDF_ROUGHNESS_FLOOR: f32 = 0.04;
const ENVIRONMENT_UP: vec3<f32> = vec3<f32>(0.0, -1.0, 0.0);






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









const CELL_SIDE: f32 = 8;
const CELL_GRID: u32 = 4u;
const OCCUPANCY_COLUMN: u32 = 65u;
const OCCUPANCY_UNIT: f32 = 0.000015259022;






const WALK_EPSILON: f32 = 1.0e-6;
const WALK_TIE: f32 = 1.0e-3;

struct Walk {
    ray: VoxelRay,
    spot: Spot,
    rank: u32,
    stride: f32,
    exit: f32,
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






const REFINE_ROUNDS: u32 = 6u;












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


fn wavefront_width() -> u32 {
    return u32(frame.viewport.z + 0.5);
}


fn wavefront_pixel(slot: u32) -> vec2<i32> {
    let width = wavefront_width();
    let local = vec2<u32>(slot % width, slot / width);
    return vec2<i32>(frame.viewport.xy + vec2<f32>(local));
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
}
