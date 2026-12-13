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
    let inside = all(position >= vec3<f32>(0.0)) && all(position < field.dims.xyz);
    let cell = brick_of(field.grid.xyz, field.dims.xyz, position);
    let base = brick_origin(cell);
    let record_index = select(NO_SLOT, field.grid.w + brick_index(field.grid.xyz, cell), inside);
    let record = volume_record(min(record_index, arrayLength(&bricks) - 1u));
    let slot = select(0u, brick_slot(record), inside);
    let kind = select(
        SPOT_NONE,
        select(select(SPOT_NONE, SPOT_EMPTY, brick_hollow(record)), SPOT_DATA, slot != 0u),
        inside,
    );
    let hit = select(NO_SLOT, record_index, inside);
    let tap = brick_tap(select(NO_SLOT, slot - 1u, slot != 0u), base);
    return Spot(tap, field.scale.xyz, field.shift.xyz, kind, hit);
}

fn volume_spot(voxel: vec3<f32>, floor: u32) -> Spot {
    let count = window_count();
    let ideal = min(floor, count - 1u);
    var spot = spot_data(ideal, voxel);
    for (var order = 1u; order < LEVEL_LIMIT; order += 1u) {
        if (spot.kind != SPOT_NONE || order >= count) {
            break;
        }
        var rank = ideal + order;
        if (rank >= count) {
            if (order <= ideal) {
                rank = ideal - order;
            } else {
                rank = ideal;
            }
        }
        let valid = rank != ideal && rank < count;
        let candidate = spot_data(min(rank, count - 1u), voxel);
        if (valid && spot.kind == SPOT_NONE && candidate.kind != SPOT_NONE) {
            spot = candidate;
        }
    }
    if (spot.kind == SPOT_NONE) {
        return spot_data(0u, voxel);
    }
    sampled_count(spot.hit);
    return spot;
}

fn sampled_count(hit: u32) {
    if (hit != NO_SLOT && frame.window.z != 0u) {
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
