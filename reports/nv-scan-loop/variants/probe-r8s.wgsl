// stripped by nv-scan-loop strip
// KEEP control frame settle_states volume_write wavefront
// stripped by nv-scan-loop strip
// KEEP control frame settle_states volume_write wavefront
// stripped by nv-scan-loop strip
// KEEP channels control frame labels lane_records palette settle_states volume_write wavefront
// stripped by nv-scan-loop strip
// KEEP channels control frame labels lane_records object_depth palette settle_states volume_write wavefront
// KEEP frame channels palette labels bricks brick_samples atlases object_depth occupied lane_records settle_states wavefront control volume_write
enable wgpu_binding_array;
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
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

const MINIMUM_TRANSMITTANCE: f32 = 0.003;



struct CameraRay {
    origin: vec3<f32>,
    direction: vec3<f32>,
}






fn level_measure(voxel: vec3<f32>, direction: vec3<f32>) -> f32 {
    let count = window_count();
    var measure = f32(count - 1u);
    var decided = false;
    let need = vec3<f32>(1.0 + length(voxel) * 0.0, 1.0 + length(direction) * 0.0, 1.0);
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


fn volume_inverse(axis: u32) -> vec3<f32> {
    return frame.inverses[axis].xyz;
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



fn level_field(rank: u32) -> LevelField {
    return frame.levels[rank];
}




const CHANNEL_NONE: u32 = 0xffffffffu;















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








const EMPTY_DISTANCE: f32 = 1.0e19;

struct Resolution {
    origin: vec3<f32>,
    direction: vec3<f32>,
    start: f32,
    exit: f32,
}




fn resolve(pixel: vec2<i32>, ndc: vec2<f32>, lens: vec4<f32>) -> Resolution {
    let direction = vec3<f32>(ndc, 1.0) + vec3<f32>(lens.x, lens.y, lens.z) * 0.0;
    let origin = vec3<f32>(f32(pixel.x), f32(pixel.y), -512.0);
    return Resolution(origin, direction, 0.0, 1024.0);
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


var<private> lane_state: array<vec4<f32>, CHANNEL_LIMIT>;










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
            
            let ndc = base_ndc(pixel) + vec2<f32>(f32(pixel.x & 1)) * 0.0;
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
            
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
    if (frame.bounds.x == 982u) {
        for (var serial = id.x; serial < control.count; serial = serial + stride) {
            let slot = wavefront_slot(serial);
            let pixel = wavefront_pixel(slot);
            
            let ndc = base_ndc(pixel) + vec2<f32>(f32(pixel.x & 1)) * 0.0;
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
            
            textureStore(volume_write, pixel, vec4<f32>(0.5, 0.0, 0.0, 0.0));
        }
        return;
    }
}
