const WALK_EPSILON: f32 = 1.0e-6;
const WALK_TIE: f32 = 1.0e-3;

struct Walk {
    ray: VoxelRay,
    spot: Spot,
    exit: f32,
}

fn inside_volume(voxel: vec3<f32>) -> bool {
    let dims = frame.dims.xyz;
    let slack = max(dims * 1.0e-5, vec3<f32>(1.0e-4));
    return all(voxel >= -slack) && all(voxel <= dims + slack);
}

fn walk_open(ray: VoxelRay, begin: f32, finish: f32) -> Walk {
    let tie = WALK_TIE / max(length(ray.rate), 1.0e-9);
    let spot = volume_spot(voxel_at(ray, begin + tie));
    let box = spot_box(spot);
    let reach = box_reach(ray, box[0], box[1]);
    let floor = begin + max(begin, 1.0) * WALK_EPSILON;
    return Walk(ray, spot, min(max(reach, floor), finish));
}

fn walk_voxel(walk: Walk, t: f32) -> vec3<f32> {
    return voxel_at(walk.ray, t);
}

fn walk_local(walk: Walk, voxel: vec3<f32>) -> vec3<f32> {
    return spot_local(walk.spot, voxel);
}

fn walk_cell_span(walk: Walk, voxel: vec3<f32>) -> f32 {
    let box = spot_cell_box(walk.spot, voxel);
    return box_span(box[0], box[1], voxel, walk.ray.rate);
}

fn spot_scale(spot: Spot) -> f32 {
    return min(spot.scale.x, min(spot.scale.y, spot.scale.z));
}