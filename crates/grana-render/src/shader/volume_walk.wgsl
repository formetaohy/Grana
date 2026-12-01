const WALK_EPSILON: f32 = 1.0e-6;

struct Walk {
    spot: Spot,
    entry: f32,
    exit: f32,
    voxel: vec3<f32>,
    rate: vec3<f32>,
    low: vec3<f32>,
    high: vec3<f32>,
    voxels: f32,
}

struct Dda {
    voxel: vec3<f32>,
    t: f32,
    next: vec3<f32>,
    delta: vec3<f32>,
}

fn inside_volume(voxel: vec3<f32>) -> bool {
    let dims = frame.dims.xyz;
    return all(voxel >= vec3<f32>(0.0)) && all(voxel <= dims);
}

fn volume_cell(voxel: vec3<f32>) -> vec3<f32> {
    return floor(clamp(voxel, vec3<f32>(0.0), frame.dims.xyz - vec3<f32>(1.0))) + vec3<f32>(0.5);
}

fn walk_open(ray: VoxelRay, begin: f32, finish: f32) -> Walk {
    let voxel = voxel_at(ray, begin);
    let spot = volume_spot(voxel);
    let box = spot_box(spot);
    let exit = box_exit(box[0], box[1], voxel, ray.rate);
    return Walk(
        spot,
        begin,
        min(begin + max(exit, max(begin, 1.0) * WALK_EPSILON), finish),
        voxel,
        ray.rate,
        box[0],
        box[1],
        length(ray.rate),
    );
}

fn walk_voxel(walk: Walk, t: f32) -> vec3<f32> {
    return walk.voxel + walk.rate * (t - walk.entry);
}

fn walk_local(walk: Walk, voxel: vec3<f32>) -> vec3<f32> {
    return spot_local(walk.spot, voxel);
}

fn walk_cell_span(walk: Walk, voxel: vec3<f32>) -> f32 {
    let box = spot_cell_box(walk.spot, voxel);
    return box_exit(box[0], box[1], voxel, walk.rate);
}

fn walk_stride(cursor: f32) -> f32 {
    return local_step(cursor);
}

fn dda_open(voxel: vec3<f32>, t: f32, rate: vec3<f32>) -> Dda {
    let grid = floor(voxel);
    let forward = rate >= vec3<f32>(0.0);
    let distance = select(voxel - grid, grid + vec3<f32>(1.0) - voxel, forward);
    let delta = vec3<f32>(1.0) / max(abs(rate), vec3<f32>(1.0e-9));
    return Dda(voxel, t, t + distance * delta, delta);
}

fn dda_advance(dda: Dda, ray: VoxelRay) -> Dda {
    var t = dda.next.x;
    var axis = 0u;
    if (dda.next.y < dda.next.x) {
        t = dda.next.y;
        axis = 1u;
    }
    if (dda.next.z < t) {
        t = dda.next.z;
        axis = 2u;
    }
    var next = dda.next;
    if (axis == 0u) {
        next.x = t + dda.delta.x;
    } else if (axis == 1u) {
        next.y = t + dda.delta.y;
    } else {
        next.z = t + dda.delta.z;
    }
    return Dda(voxel_at(ray, t), t, next, dda.delta);
}

fn dda_skip(dda: Dda, ray: VoxelRay, span: f32, finish: f32) -> Dda {
    let t = min(dda.t + max(span, max(dda.t, 1.0) * WALK_EPSILON), finish);
    return dda_open(voxel_at(ray, t), t, ray.rate);
}