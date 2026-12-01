@group(1) @binding(0) var<storage, read_write> bricks: array<BrickRecord>;
@group(1) @binding(1) var<uniform> schedule: ScheduleData;
@group(2) @binding(0) var<storage, read_write> plan: array<atomic<u32>>;

struct Box {
    low: vec3<f32>,
    high: vec3<f32>,
    shown: bool,
}

fn box_bounds(
    origin: vec3<f32>,
    axes: array<vec3<f32>, 3>,
    low: vec3<f32>,
    high: vec3<f32>,
) -> array<vec3<f32>, 2> {
    var world_low = origin;
    var world_high = origin;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let first = axes[axis] * low[axis];
        let second = axes[axis] * high[axis];
        world_low += min(first, second);
        world_high += max(first, second);
    }
    return array<vec3<f32>, 2>(world_low, world_high);
}

fn window_rank(index: u32) -> u32 {
    let count = window_count();
    var rank = 0u;
    for (var held = 0u; held < count; held += 1u) {
        if (frame.levels[held].span.x <= index) {
            rank = held;
        }
    }
    return rank;
}

fn window_cell(field: LevelField, offset: u32) -> vec3<u32> {
    let grid = field.grid.xyz;
    return vec3<u32>(
        offset % grid.x,
        (offset / grid.x) % grid.y,
        offset / (grid.x * grid.y),
    );
}

fn volume_bucket(center: vec3<f32>) -> u32 {
    let distance = max(length(center - frame.eye.xyz) * schedule.bucket_scale, 0.0);
    return min(u32(floor(distance)), BUCKETS - 1u);
}

fn window_visible(field: LevelField, cell: vec3<u32>) -> Box {
    let low = (vec3<f32>(cell) * BRICK_SIDE - field.shift.xyz) / field.scale.xyz;
    let high = (min(
        vec3<f32>(cell) * BRICK_SIDE + vec3<f32>(BRICK_SIDE),
        field.dims.xyz,
    ) - field.shift.xyz) / field.scale.xyz;
    let bounds = box_bounds(
        volume_origin(),
        array<vec3<f32>, 3>(
            volume_axis(0u),
            volume_axis(1u),
            volume_axis(2u),
        ),
        low,
        high,
    );
    let culled = outside_frustum(bounds[0], bounds[1])
        || outside_region_bounds(bounds[0], bounds[1])
        || outside_slice(bounds[0], bounds[1]);
    return Box(bounds[0], bounds[1], !culled);
}

@compute @workgroup_size(64)
fn volume_count(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= frame.window.y) {
        return;
    }
    let rank = window_rank(id.x);
    let field = frame.levels[rank];
    let cell = window_cell(field, id.x - field.span.x);
    if (brick_hollow(bricks[field.grid.w + brick_index(field.grid.xyz, cell)])) {
        return;
    }
    let box = window_visible(field, cell);
    if (!box.shown) {
        return;
    }
    atomicAdd(&plan[0], 1u);
    atomicAdd(&plan[VISIBLE_BASE + volume_bucket(0.5 * (box.low + box.high))], 1u);
}

@compute @workgroup_size(64)
fn volume_scatter(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= frame.window.y) {
        return;
    }
    let rank = window_rank(id.x);
    let field = frame.levels[rank];
    let offset = id.x - field.span.x;
    let cell = window_cell(field, offset);
    let record = bricks[field.grid.w + brick_index(field.grid.xyz, cell)];
    if (brick_hollow(record)) {
        return;
    }
    let box = window_visible(field, cell);
    if (!box.shown) {
        return;
    }
    let bucket = volume_bucket(0.5 * (box.low + box.high));
    let base = atomicLoad(&plan[BASE_BASE + bucket]);
    if (base == EXCLUDED) {
        return;
    }
    let fill = atomicAdd(&plan[FILL_BASE + bucket], 1u);
    var entry = offset | (rank << LEVEL_SHIFT);
    if (brick_slot(record) == 0u) {
        entry = entry | MISSING;
    }
    atomicStore(&plan[DEMAND_BASE + base + fill], entry);
}