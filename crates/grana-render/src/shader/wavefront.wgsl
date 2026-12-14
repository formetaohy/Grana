@group(1) @binding(0) var<storage, read_write> control: Control;

@group(2) @binding(0) var<storage, read> invalidations: array<u32>;
@group(2) @binding(1) var<storage, read_write> march_states: array<MarchState>;
@group(2) @binding(2) var<storage, read_write> ray_tags: array<atomic<u32>>;
@group(2) @binding(3) var<storage, read_write> retire_cursors: array<atomic<u32>>;
@group(2) @binding(4) var<storage, read_write> counts: array<u32>;

@compute @workgroup_size(1)
fn wavefront_fill() {
    control.x = clamp((wavefront_pixel_count() + MARCH_TILE - 1u) / MARCH_TILE, 1u, GROUP_LIMIT);
    control.y = ray_slots_uniform();
    control.z = 1u;
}

@compute @workgroup_size(64)
fn wavefront_invalidate(
    @builtin(local_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let across = invalidation_tile_count_x();
    let width = wavefront_width();
    for (var tile = group.x; tile < invalidation_tile_count(); tile = tile + groups.x) {
        if (invalidations[tile] == 0u) {
            continue;
        }
        let origin = vec2<u32>(tile % across, tile / across) * INVALIDATION_TILE;
        let capacity = invalidation_tile_capacity(tile);
        let tile_width = min(INVALIDATION_TILE, width - origin.x);
        for (var index = id.x; index < capacity; index = index + 64u) {
            let source = invalidation_tile_pixel(tile_width, origin, width, index);
            counts[source] = 0u;
            atomicStore(&retire_cursors[source], 0u);
            for (var ray = 0u; ray < ray_slots(); ray = ray + 1u) {
                var fresh = fresh_march();
                fresh.epoch = ray;
                march_states[source * ray_slots() + ray] = fresh;
                atomicStore(&ray_tags[source * ray_slots() + ray], RAY_CONSUMED);
            }
        }
    }
}
