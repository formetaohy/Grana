const WALK_EPSILON: f32 = 1.0e-6;
const WALK_TIE: f32 = 1.0e-3;
const WALK_NUDGE: f32 = 1.0e-2;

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

fn walk_nudge(ray: VoxelRay, cursor: f32) -> f32 {
    let magnitude = max(length(voxel_at(ray, cursor)), 1.0);
    return max(WALK_NUDGE, magnitude * 1.0e-5);
}

fn walk_open(ray: VoxelRay, pixel: vec2<i32>, direction: vec3<f32>, begin: f32, finish: f32) -> Walk {
    let magnitude = max(length(voxel_at(ray, begin)), 1.0);
    let tie = max(WALK_TIE, magnitude * 5.0e-7) / max(length(ray.rate), 1.0e-9);
    let entry = voxel_at(ray, begin + tie);
    let measure = level_measure(entry, direction);
    let coin = level_coin(sample_seed(pixel), entry);
    let rank = level_rank(measure, coin);
    let spot = volume_spot(entry, rank);
    let reach = walk_exit(ray, spot);
    let exit = min(max(reach, begin + walk_nudge(ray, begin)), finish);
    return Walk(
        ray,
        spot,
        rank,
        walk_stride(spot.scale, ray.rate),
        exit,
    );
}

fn walk_voxel(walk: Walk, t: f32) -> vec3<f32> {
    return voxel_at(walk.ray, t);
}

fn cell_span(spot: Spot, voxel: vec3<f32>, rate: vec3<f32>) -> f32 {
    let box = spot_cell_box(spot, voxel);
    return box_span(box[0], box[1], voxel, rate);
}
