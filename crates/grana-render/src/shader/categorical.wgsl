const NO_CLASS: u32 = 0xffffffffu;

struct PickHit {
    found: bool,
    reach: f32,
    row: u32,
}

fn no_pick_hit() -> PickHit {
    return PickHit(false, UNREACHED_DEPTH, NO_CLASS);
}

fn categorical_texel(spot: Spot, local: vec3<f32>) -> vec3<u32> {
    return tap_atlas_texel(spot.tap)
        + vec3<u32>(floor(clamp(local, vec3<f32>(0.0), vec3<f32>(BRICK_SIDE - 1.0))));
}

fn pick_categorical(
    origin: vec3<f32>,
    begin: f32,
    finish: f32,
    direction: vec3<f32>,
) -> PickHit {
    if (!categorical_active() || finish <= begin) {
        return no_pick_hit();
    }
    let packs = categorical_pack_mask();
    let ray = voxel_ray(origin, direction);
    var dda = dda_open(voxel_at(ray, begin), begin, ray.rate);
    var spot = volume_spot(vec3<f32>(dda.cell) + vec3<f32>(0.5));
    var key = vec3<u32>(0xffffffffu);
    var steps = 0u;
    while (dda.t < finish && steps < frame.bounds.z && dda_inside(dda.cell)) {
        steps += 1u;
        let voxel = vec3<f32>(dda.cell) + vec3<f32>(0.5);
        let field = level_field(0u);
        let cell = brick_of(field.grid.xyz, field.dims.xyz, voxel);
        if (any(cell != key)) {
            key = cell;
            spot = volume_spot(voxel);
        }
        if (spot.kind != SPOT_DATA) {
            let box = spot_box(spot);
            dda = dda_skip(dda, ray, box[0], box[1], finish);
            continue;
        }
        let slot = spot.tap.slot;
        if (!categorical_brick(slot, packs)) {
            let box = spot_box(spot);
            dda = dda_skip(dda, ray, box[0], box[1], finish);
            continue;
        }
        let index = cell_index(cell_coord(spot_local(spot, voxel)));
        if (!categorical_cell(slot, index, packs)) {
            let box = spot_cell_box(spot, voxel);
            dda = dda_skip(dda, ray, box[0], box[1], finish);
            continue;
        }
        let texel = categorical_texel(spot, spot_local(spot, voxel));
        for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
            if (!pack_active(pack) || !pack_categorical(pack)) {
                continue;
            }
            let values = textureLoad(atlases[pack], texel, 0);
            for (var component = 0u; component < PACK; component += 1u) {
                let channel = pack * PACK + component;
                if (!channel_categorical(channel) || !channel_active(channel)) {
                    continue;
                }
                let value = values[component];
                if (label_alpha(channel, value) <= 0.0) {
                    continue;
                }
                return PickHit(true, dda.t, label_index(channel, value));
            }
        }
        dda = dda_advance(dda);
    }
    return no_pick_hit();
}
