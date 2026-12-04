@group(1) @binding(0) var<storage, read> bricks: array<BrickRecord>;
@group(2) @binding(0) var atlases: binding_array<texture_3d<f32>, 4>;
@group(2) @binding(1) var atlas_sampler: sampler;

const ISO_EXTINCTION: f32 = 8.0;
const ISO_SOFTNESS: f32 = 0.04;
const CELL_SIDE: f32 = 8.0;
const CELL_GRID: u32 = 4u;
const LEVEL_EXIT: f32 = 1.0e20;
const SLAB_EPSILON: f32 = 1.0e-2;

const SPOT_NONE: u32 = 0u;
const SPOT_EMPTY: u32 = 1u;
const SPOT_DATA: u32 = 2u;

struct Spot {
    tap: BrickTap,
    scale: vec3<f32>,
    shift: vec3<f32>,
    kind: u32,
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

fn slab_covers(base: vec3<f32>, scale: vec3<f32>, shift: vec3<f32>) -> bool {
    let plane = frame.slab.xy;
    if (plane.y <= plane.x) {
        return true;
    }
    let axis = u32(frame.slab.w);
    let low = (base - shift) / scale;
    let high = low + vec3<f32>(BRICK_SIDE) / scale;
    return low[axis] >= plane.x - SLAB_EPSILON && high[axis] <= plane.y + SLAB_EPSILON;
}

fn volume_spot(voxel: vec3<f32>) -> Spot {
    let count = window_count();
    for (var rank = 0u; rank < count; rank += 1u) {
        let field = level_field(rank);
        let position = level_position(field, voxel);
        let cell = brick_of(field.grid.xyz, field.dims.xyz, position);
        let record = volume_record(field.grid.w + brick_index(field.grid.xyz, cell));
        let slot = brick_slot(record);
        let base = brick_origin(cell);
        if (slot != 0u && slab_covers(base, field.scale.xyz, field.shift.xyz)) {
            return Spot(brick_tap(slot - 1u, base), field.scale.xyz, field.shift.xyz, SPOT_DATA);
        }
        if (brick_hollow(record)) {
            return Spot(brick_tap(NO_SLOT, base), field.scale.xyz, field.shift.xyz, SPOT_EMPTY);
        }
    }
    let field = level_field(0u);
    let cell = brick_of(field.grid.xyz, field.dims.xyz, level_position(field, voxel));
    return Spot(
        brick_tap(NO_SLOT, brick_origin(cell)),
        field.scale.xyz,
        field.shift.xyz,
        SPOT_NONE,
    );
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

fn tap_blend(pack: u32, tap: BrickTap, local: vec3<f32>) -> vec4<f32> {
    let p = local - vec3<f32>(0.5);
    let base = clamp(vec3<i32>(floor(p)), vec3<i32>(-1), vec3<i32>(i32(BRICK_SIDE) - 1));
    let weight = clamp(p - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    let low = vec3<u32>(vec3<i32>(slot_cell(tap.slot) * PADDED_TEXEL) + vec3<i32>(1) + base);
    let x00 = textureLoad(atlases[pack], low, 0);
    let x10 = textureLoad(atlases[pack], low + vec3<u32>(1u, 0u, 0u), 0);
    let x01 = textureLoad(atlases[pack], low + vec3<u32>(0u, 1u, 0u), 0);
    let x11 = textureLoad(atlases[pack], low + vec3<u32>(1u, 1u, 0u), 0);
    let y00 = textureLoad(atlases[pack], low + vec3<u32>(0u, 0u, 1u), 0);
    let y10 = textureLoad(atlases[pack], low + vec3<u32>(1u, 0u, 1u), 0);
    let y01 = textureLoad(atlases[pack], low + vec3<u32>(0u, 1u, 1u), 0);
    let y11 = textureLoad(atlases[pack], low + vec3<u32>(1u, 1u, 1u), 0);
    let near = mix(mix(x00, x10, weight.x), mix(x01, x11, weight.x), weight.y);
    let far = mix(mix(y00, y10, weight.x), mix(y01, y11, weight.x), weight.y);
    return mix(near, far, weight.z);
}

fn nearest_components(mask: u32) -> vec4<bool> {
    return vec4<bool>(
        (mask & 1u) != 0u,
        (mask & 2u) != 0u,
        (mask & 4u) != 0u,
        (mask & 8u) != 0u,
    );
}

fn tap_nearest(pack: u32, tap: BrickTap, local: vec3<f32>) -> vec4<f32> {
    let snapped = tap_atlas_texel(tap)
        + vec3<u32>(floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE - 1.0))));
    return textureLoad(atlases[pack], snapped, 0);
}

fn tap_fetch(pack: u32, tap: BrickTap, local: vec3<f32>) -> vec4<f32> {
    let mask = pack_nearest(pack);
    if (mask == 0u) {
        return tap_blend(pack, tap, local);
    }
    let exact = tap_nearest(pack, tap, local);
    if (mask == PACK_MASK) {
        return exact;
    }
    return select(tap_blend(pack, tap, local), exact, nearest_components(mask));
}

fn spot_fetch(pack: u32, spot: Spot, voxel: vec3<f32>) -> vec4<f32> {
    if (spot.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    return tap_fetch(pack, spot.tap, spot_local(spot, voxel));
}