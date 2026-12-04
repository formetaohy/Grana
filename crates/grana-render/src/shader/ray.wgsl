@group(3) @binding(0) var object_depth: texture_depth_2d;

const EMPTY_DISTANCE: f32 = 1.0e19;

struct Resolution {
    origin: vec3<f32>,
    direction: vec3<f32>,
    start: f32,
    exit: f32,
    phase: f32,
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

fn stratified(pixel: vec2<i32>, phase: f32) -> f32 {
    let rotation = sample_noise(vec2<f32>(pixel), 0.0);
    return fract(rotation + phase * 0.6180339887498949);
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

fn slab_interval(ray: VoxelRay) -> vec2<f32> {
    if (frame.slab.y <= frame.slab.x) {
        return vec2<f32>(-1.0e20, 1.0e20);
    }
    let axis = u32(frame.slab.w);
    let rate = ray.rate[axis];
    let plane = frame.slab.xy;
    if (abs(rate) < 1.0e-9) {
        let inside = ray.start[axis] >= plane.x && ray.start[axis] <= plane.y;
        return select(vec2<f32>(1.0, -1.0), vec2<f32>(-1.0e20, 1.0e20), inside);
    }
    let first = (plane.x - ray.start[axis]) / rate;
    let second = (plane.y - ray.start[axis]) / rate;
    return vec2<f32>(min(first, second), max(first, second));
}

fn resolve(pixel: vec2<i32>, ndc: vec2<f32>, index: f32, lens: vec4<f32>) -> Resolution {
    let ray = camera_ray(ndc, lens);
    let origin = ray.origin;
    let direction = ray.direction;
    let interval = volume_interval(volume_local(origin), volume_rate(direction));
    let slab = slab_interval(voxel_ray(origin, direction));
    let object = object_distance(origin, textureLoad(object_depth, pixel, 0), ndc);
    let region = region_interval(origin, direction);
    let plane = clip_interval(origin, direction);
    let clip = vec2<f32>(max(region.x, plane.x), min(region.y, plane.y));
    let exit = min(interval.y, min(min(object, clip.y), slab.y));
    let start = max(max(interval.x, 0.0), max(clip.x, slab.x));
    let phase = stratified(pixel, index);
    return Resolution(origin, direction, start, exit, phase);
}
