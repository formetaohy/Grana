const WALK_EPSILON: f32 = 1.0e-6;
const WALK_TIE: f32 = 1.0e-3;

struct Walk {
    ray: VoxelRay,
    fine: Spot,
    coarse: Spot,
    nearest: Spot,
    weight: f32,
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

fn walk_open(ray: VoxelRay, direction: vec3<f32>, begin: f32, finish: f32) -> Walk {
    let tie = WALK_TIE / max(length(ray.rate), 1.0e-9);
    let entry = voxel_at(ray, begin + tie);
    let pair = level_pair(level_measure(entry, direction, frame.march.x));
    let base = u32(pair.x);
    let count = window_count();
    var fine = volume_spot(entry, base);
    var coarse = volume_spot(entry, min(base + 1u, count - 1u));
    var weight = pair.y;
    if (base + 1u >= count || fine.kind != SPOT_DATA) {
        fine = coarse;
        weight = 0.0;
    } else if (coarse.kind != SPOT_DATA) {
        weight = 0.0;
    }
    let reach = min(walk_exit(ray, fine), walk_exit(ray, coarse));
    let step = begin + max(begin, 1.0) * WALK_EPSILON;
    return Walk(
        ray,
        fine,
        coarse,
        volume_spot(entry, base + u32(pair.y + 0.5)),
        weight,
        min(max(reach, step), finish),
    );
}

fn walk_voxel(walk: Walk, t: f32) -> vec3<f32> {
    return voxel_at(walk.ray, t);
}

fn walk_scale(walk: Walk) -> f32 {
    let fine = min(walk.fine.scale.x, min(walk.fine.scale.y, walk.fine.scale.z));
    if (walk.weight <= 0.0) {
        return fine;
    }
    let coarse = min(walk.coarse.scale.x, min(walk.coarse.scale.y, walk.coarse.scale.z));
    return mix(fine, coarse, walk.weight);
}

fn cell_span(spot: Spot, voxel: vec3<f32>, rate: vec3<f32>) -> f32 {
    let box = spot_cell_box(spot, voxel);
    return box_span(box[0], box[1], voxel, rate);
}
