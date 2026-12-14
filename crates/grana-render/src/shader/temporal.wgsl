struct TemporalData {
    flags: vec4<f32>,
}

@group(1) @binding(0) var<uniform> temporal: TemporalData;
@group(1) @binding(1) var current: texture_2d<f32>;
@group(1) @binding(2) var<storage, read_write> mean: array<vec4<f32>>;
@group(1) @binding(3) var<storage, read_write> counts: array<u32>;
@group(1) @binding(4) var resolved_write: texture_storage_2d<rgba16float, write>;
@group(1) @binding(5) var<storage, read_write> ray_tags: array<atomic<u32>>;
@group(1) @binding(6) var<storage, read_write> retire_cursors: array<atomic<u32>>;
@group(1) @binding(7) var<storage, read> ray_colors: array<vec4<f32>>;

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    if (id.y != 0u) {
        return;
    }
    let count = wavefront_pixel_count();
    let stride = groups.x * 64u;
    for (var slot = id.x; slot < count; slot = slot + stride) {
        let pixel = wavefront_pixel(slot);
        if (temporal.flags.x < 0.5) {
            counts[slot] = 0u;
            atomicStore(&retire_cursors[slot], 0u);
            for (var ray = 0u; ray < ray_slots(); ray = ray + 1u) {
                atomicStore(&ray_tags[slot * ray_slots() + ray], RAY_CONSUMED);
            }
            textureStore(resolved_write, pixel, textureLoad(current, pixel, 0));
            continue;
        }
        var retired = 0u;
        loop {
            let cursor = atomicLoad(&retire_cursors[slot]);
            let ray = cursor % ray_slots();
            let lane_index = slot * ray_slots() + ray;
            let tag = atomicLoad(&ray_tags[lane_index]);
            if ((tag & RAY_EPOCH) != cursor + 1u || tag == RAY_CONSUMED) {
                break;
            }
            let held = counts[slot];
            let next = held + 1u;
            mean[slot] = (mean[slot] * f32(held) + ray_colors[lane_index]) / f32(next);
            counts[slot] = next;
            atomicStore(&ray_tags[lane_index], RAY_CONSUMED);
            atomicStore(&retire_cursors[slot], cursor + 1u);
            retired = retired + 1u;
        }
        if (retired > 0u) {
            textureStore(resolved_write, pixel, mean[slot]);
        } else if (counts[slot] == 0u) {
            textureStore(resolved_write, pixel, textureLoad(current, pixel, 0));
        }
    }
}
