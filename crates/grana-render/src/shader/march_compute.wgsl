@group(6) @binding(0) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(6) @binding(1) var<storage, read> wavefront: array<u32>;
@group(6) @binding(2) var<storage, read> control: Control;
@group(6) @binding(3) var volume_write: texture_storage_2d<r32float, write>;
@group(6) @binding(4) var<storage, read_write> march_states: array<MarchState>;
@group(6) @binding(5) var<storage, read_write> ray_colors: array<vec4<f32>>;
@group(6) @binding(6) var<storage, read_write> ray_tags: array<atomic<u32>>;

fn wavefront_slot(serial: u32) -> u32 {
    if (control.mode == CONTROL_IDENTITY) {
        return serial;
    }
    return wavefront[serial];
}

fn base_ndc(pixel: vec2<i32>) -> vec2<f32> {
    let local = (vec2<f32>(pixel) - frame.viewport.xy + vec2<f32>(0.5, 0.5)) / frame.viewport.zw;
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}

fn load_lanes(pixel: vec2<i32>, ray: u32) {
    let stride = lane_stride();
    let base = (pixel_slot(pixel) * ray_slots() + ray) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        lane_state[channel] = select(empty_lane(channel), lane_records[base + channel], channel_active(channel));
    }
}

fn composite_lanes() -> vec4<f32> {
    let stride = lane_stride();
    var colour = vec3<f32>(0.0);
    var held = 1.0;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        let lane = resolve_lane(channel, lane_state[channel]);
        colour += held * lane.rgb;
        held *= 1.0 - clamp(lane.a, 0.0, 1.0);
    }
    return vec4<f32>(colour, 1.0 - held);
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let ray = id.y;
    if (ray >= ray_slots()) {
        return;
    }
    let stride = groups.x * MARCH_TILE;
    let persisted = frame.flags.y > 0.5;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let slot = wavefront_slot(serial);
        let pixel = wavefront_pixel(slot);
        let lane_index = pixel_slot(pixel) * ray_slots() + ray;
        var state = march_states[lane_index];
        if (!persisted || (state.flags & (MARCH_STARTED | MARCH_DONE)) == 0u) {
            reset_lanes();
            state = fresh_march();
            state.epoch = ray;
        } else {
            load_lanes(pixel, ray);
        }
        var advance = true;
        if ((state.flags & MARCH_DONE) != 0u) {
            if (atomicLoad(&ray_tags[lane_index]) == RAY_CONSUMED) {
                ray_colors[lane_index] = composite_lanes();
                let tag = (state.epoch + 1u) | select(RAY_BLOCKED, 0u, (state.flags & MARCH_PROVEN) != 0u);
                atomicStore(&ray_tags[lane_index], tag);
                state.epoch = state.epoch + ray_slots();
                state.cursor = 0.0;
                state.edge = 0.0;
                state.depth = UNREACHED_DEPTH;
                state.spent = 0u;
                state.proven = 0u;
                state.row = NO_ROW;
                state.flags = 0u;
                reset_lanes();
            } else {
                advance = false;
            }
        }
        var depth = state.depth;
        if (advance) {
            let epoch = state.epoch;
            let ndc = jittered_at(epoch, pixel, base_ndc(pixel));
            let resolution = resolve(pixel, ndc, frame.lens);
            let march = march_segment(pixel, resolution, epoch, &state);
            depth = march.depth;
        }
        march_states[lane_index] = state;
        store_lanes(pixel, ray);
        if (ray == 0u) {
            textureStore(volume_write, pixel, vec4<f32>(depth, 0.0, 0.0, 0.0));
        }
    }
}
