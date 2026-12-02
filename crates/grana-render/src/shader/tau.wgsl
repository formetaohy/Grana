@group(3) @binding(0) var tau_output: texture_storage_3d<rgba8unorm, write>;

@group(4) @binding(0) var<uniform> tau_frame: vec4<u32>;
@group(4) @binding(1) var<storage, read> tau_regions: array<vec4<u32>>;

const COLUMN_EPSILON: f32 = 1.0e-6;
const COLUMN_REACH: f32 = 1.0e20;

fn tau_covered(texel: vec2<u32>) -> bool {
    if (tau_frame.y != 0u) {
        return true;
    }
    for (var index = 0u; index < tau_frame.x; index += 1u) {
        let rect = tau_regions[index];
        if (texel.x >= rect.x && texel.x < rect.z && texel.y >= rect.y && texel.y < rect.w) {
            return true;
        }
    }
    return false;
}

struct Column {
    start: vec3<f32>,
    rate: vec3<f32>,
    dims: vec3<f32>,
    count: u32,
}

struct Block {
    box: array<vec3<f32>, 2>,
    spot: Spot,
    packs: u32,
    end: u32,
}

fn column_of(uv: vec2<f32>, stride: f32, count: u32) -> Column {
    let dims = frame.dims.xyz;
    let origin = (frame.light_inverse * vec4<f32>(uv, 0.0, 1.0)).xyz;
    let advance = (frame.light_inverse * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz;
    let rate = volume_rate(advance) * dims * stride;
    return Column(volume_local(origin) * dims + rate * 0.5, rate, dims, count);
}

fn reach_layers(column: Column) -> vec2<u32> {
    var low = 0.0;
    var high = f32(column.count);
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let rate = column.rate[axis];
        let start = column.start[axis];
        let extent = column.dims[axis];
        if (abs(rate) <= COLUMN_EPSILON) {
            if (start < 0.0 || start > extent) {
                return vec2<u32>(0u);
            }
            continue;
        }
        let first = (0.0 - start) / rate;
        let second = (extent - start) / rate;
        low = max(low, min(first, second));
        high = min(high, max(first, second));
    }
    let start = u32(clamp(ceil(low), 0.0, f32(column.count)));
    let end = u32(clamp(ceil(high), f32(start), f32(column.count)));
    return vec2<u32>(start, end);
}

fn exit_layer(
    column: Column,
    voxel: vec3<f32>,
    box: array<vec3<f32>, 2>,
    layer: u32,
) -> u32 {
    var exit = COLUMN_REACH;
    for (var axis = 0u; axis < 3u; axis += 1u) {
        let rate = column.rate[axis];
        if (abs(rate) > COLUMN_EPSILON) {
            let bound = select(box[0][axis], box[1][axis], rate > 0.0);
            exit = min(exit, (bound - voxel[axis]) / rate);
        }
    }
    let reach = min(exit, f32(column.count));
    return min(u32(max(ceil(reach), f32(layer) + 1.0)), column.count);
}

fn block_at(column: Column, voxel: vec3<f32>, layer: u32, cat_packs: u32) -> Block {
    let spot = volume_spot(voxel);
    let whole = spot_box(spot);
    if (spot.kind != SPOT_DATA || !volume_brick_occupied(spot.tap.slot, cat_packs)) {
        return Block(whole, spot, 0u, exit_layer(column, voxel, whole, layer));
    }
    let index = cell_index(cell_coord(spot_local(spot, voxel)));
    var packs = 0u;
    if (volume_cell_occupied(spot.tap.slot, index, cat_packs)) {
        packs = occupied_packs(spot.tap.slot, index) & frame.packs.y;
    }
    let cell = spot_cell_box(spot, voxel);
    let end = select(
        exit_layer(column, voxel, cell, layer),
        exit_layer(column, voxel, whole, layer),
        packs == 0u,
    );
    return Block(whole, spot, packs, end);
}

fn source_extinction(packs: u32, spot: Spot, voxel: vec3<f32>) -> f32 {
    var extinction = 0.0;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if ((packs & (1u << pack)) == 0u) {
            continue;
        }
        let values = spot_fetch(pack, spot, voxel);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_active(channel)) {
                continue;
            }
            extinction += channel_extinction(channel, values[component]);
        }
    }
    return extinction;
}

@compute @workgroup_size(4, 4, 1)
fn tau_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(tau_output);
    if (id.x >= dims.x || id.y >= dims.y) {
        return;
    }
    if (!tau_covered(id.xy)) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / vec2<f32>(dims.xy);
    let column = column_of(uv, 1.0 / f32(dims.z), dims.z);
    let scale = length(column.rate);
    let reach = reach_layers(column);
    var tau = 0.0;
    var layer = 0u;
    while (layer < reach.x) {
        textureStore(
            tau_output,
            vec3<u32>(id.xy, layer),
            vec4<f32>(encoded_tau(tau), 0.0, 0.0, 1.0),
        );
        layer += 1u;
    }
    let cat_packs = categorical_pack_mask();
    while (layer < reach.y) {
        let block = block_at(column, column.start + column.rate * f32(layer), layer, cat_packs);
        let stop = min(block.end, reach.y);
        if (block.packs == 0u) {
            while (layer < stop) {
                textureStore(
                    tau_output,
                    vec3<u32>(id.xy, layer),
                    vec4<f32>(encoded_tau(tau), 0.0, 0.0, 1.0),
                );
                layer += 1u;
            }
            continue;
        }
        while (layer < stop) {
            let voxel = column.start + column.rate * f32(layer);
            let step_tau = source_extinction(block.packs, block.spot, voxel) * scale;
            textureStore(
                tau_output,
                vec3<u32>(id.xy, layer),
                vec4<f32>(encoded_tau(tau), 0.0, 0.0, 1.0),
            );
            tau += step_tau;
            layer += 1u;
        }
    }
    while (layer < dims.z) {
        textureStore(
            tau_output,
            vec3<u32>(id.xy, layer),
            vec4<f32>(encoded_tau(tau), 0.0, 0.0, 1.0),
        );
        layer += 1u;
    }
}