const WALK_EPSILON: f32 = 1.0e-6;
const NO_AXIS: u32 = 3u;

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
    cell: vec3<i32>,
    step: vec3<i32>,
    t: f32,
    next: vec3<f32>,
    delta: vec3<f32>,
}

fn inside_volume(voxel: vec3<f32>) -> bool {
    let dims = frame.dims.xyz;
    let slack = max(dims * 1.0e-5, vec3<f32>(1.0e-4));
    return all(voxel >= -slack) && all(voxel <= dims + slack);
}

fn dda_inside(cell: vec3<i32>) -> bool {
    let limit = vec3<i32>(frame.dims.xyz);
    return all(cell >= vec3<i32>(0)) && all(cell < limit);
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

fn spot_scale(spot: Spot) -> f32 {
    return min(spot.scale.x, min(spot.scale.y, spot.scale.z));
}

fn walk_stride(walk: Walk, cursor: f32) -> f32 {
    return max(local_step(cursor), frame.march.x / spot_scale(walk.spot));
}

fn dda_crossing(voxel: vec3<f32>, rate: vec3<f32>) -> vec3<f32> {
    let magnitude = abs(rate);
    let moving = magnitude > vec3<f32>(1.0e-9);
    let delta = select(
        vec3<f32>(LEVEL_EXIT),
        vec3<f32>(1.0) / max(magnitude, vec3<f32>(1.0e-9)),
        moving,
    );
    let low = vec3<f32>(vec3<i32>(floor(voxel)));
    let distance = select(
        max(voxel - low, vec3<f32>(0.0)),
        max(low + vec3<f32>(1.0) - voxel, vec3<f32>(0.0)),
        rate >= vec3<f32>(0.0),
    );
    return select(vec3<f32>(LEVEL_EXIT), distance * delta, moving);
}

fn dda_open(voxel: vec3<f32>, t: f32, rate: vec3<f32>) -> Dda {
    let limit = frame.dims.xyz - vec3<f32>(1.0);
    let cell = vec3<i32>(clamp(floor(voxel), vec3<f32>(0.0), limit));
    let step = select(vec3<i32>(-1), vec3<i32>(1), rate >= vec3<f32>(0.0));
    let magnitude = abs(rate);
    let delta = select(
        vec3<f32>(LEVEL_EXIT),
        vec3<f32>(1.0) / max(magnitude, vec3<f32>(1.0e-9)),
        magnitude > vec3<f32>(1.0e-9),
    );
    return Dda(cell, step, t, vec3<f32>(t) + dda_crossing(voxel, rate), delta);
}

fn dda_advance(dda: Dda) -> Dda {
    var t = dda.next.x;
    var axis = 0u;
    if (dda.next.y < t) {
        t = dda.next.y;
        axis = 1u;
    }
    if (dda.next.z < t) {
        t = dda.next.z;
        axis = 2u;
    }
    var cell = dda.cell;
    var next = dda.next;
    if (axis == 0u) {
        cell.x += dda.step.x;
        next.x = t + dda.delta.x;
    } else if (axis == 1u) {
        cell.y += dda.step.y;
        next.y = t + dda.delta.y;
    } else {
        cell.z += dda.step.z;
        next.z = t + dda.delta.z;
    }
    return Dda(cell, dda.step, t, next, dda.delta);
}

fn dda_skip(dda: Dda, ray: VoxelRay, low: vec3<f32>, high: vec3<f32>, finish: f32) -> Dda {
    let pos = voxel_at(ray, dda.t);
    var span = LEVEL_EXIT;
    var axis = NO_AXIS;
    for (var a = 0u; a < 3u; a += 1u) {
        let rate = ray.rate[a];
        if (abs(rate) > 1.0e-9) {
            let far = select(low[a], high[a], rate > 0.0);
            let reach = (far - pos[a]) / rate;
            if (reach < span) {
                span = reach;
                axis = a;
            }
        }
    }
    if (axis == NO_AXIS) {
        return dda_advance(dda);
    }
    let t = min(dda.t + max(span, 0.0), finish);
    if (t >= finish) {
        return Dda(dda.cell, dda.step, finish, dda.next, dda.delta);
    }
    let hit = voxel_at(ray, t);
    let far_plane = select(low[axis], high[axis], ray.rate[axis] > 0.0);
    let snapped = select(far_plane, round(far_plane), abs(far_plane - round(far_plane)) < 1.0e-3);
    let across = select(i32(ceil(snapped)) - 1, i32(floor(snapped)), ray.rate[axis] > 0.0);
    var cell = vec3<i32>(floor(hit));
    if (axis == 0u) {
        cell.x = across;
    } else if (axis == 1u) {
        cell.y = across;
    } else {
        cell.z = across;
    }
    if (!dda_inside(cell) || all(cell == dda.cell)) {
        return dda_advance(dda);
    }
    let crossing = dda_crossing(hit, ray.rate);
    return Dda(cell, dda.step, t, vec3<f32>(t) + crossing, dda.delta);
}