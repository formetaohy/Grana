@group(6) @binding(0) var<storage, read_write> settle_states: array<atomic<u32>>;
@group(6) @binding(1) var<storage, read> wavefront: array<u32>;
@group(6) @binding(2) var<storage, read> control: Control;
@group(6) @binding(3) var volume_write: texture_storage_2d<r32float, write>;
@group(6) @binding(4) var<storage, read_write> march_states: array<MarchState>;
@group(6) @binding(5) var<storage, read_write> march_lanes: array<vec4<f32>>;

fn base_ndc(pixel: vec2<i32>) -> vec2<f32> {
    let local = (vec2<f32>(pixel) - frame.viewport.xy + vec2<f32>(0.5, 0.5)) / frame.viewport.zw;
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}

fn load_lanes(pixel: vec2<i32>) {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        lane_state[channel] = select(empty_lane(channel), march_lanes[base + channel], channel_active(channel));
    }
}

fn store_march_lanes(pixel: vec2<i32>) {
    let stride = lane_stride();
    let base = pixel_slot(pixel) * stride;
    for (var channel = 0u; channel < stride; channel += 1u) {
        if (channel_active(channel)) {
            march_lanes[base + channel] = lane_state[channel];
        }
    }
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let stride = groups.x * MARCH_TILE;
    let persisted = frame.flags.y > 0.5;
    for (var serial = id.x; serial < control.count; serial = serial + stride) {
        let slot = wavefront_slot(serial);
        let pixel = wavefront_pixel(slot);
        var state = march_states[slot];
        var epoch = state.epoch;
        if (!persisted) {
            epoch = 0u;
            reset_lanes();
            state.cursor = 0.0;
            state.edge = 0.0;
            state.depth = UNREACHED_DEPTH;
            state.spent = 0u;
            state.flags = 0u;
            state.proven = 0u;
            state.row = NO_ROW;
        } else if ((state.flags & MARCH_DONE) != 0u) {
            epoch = state.epoch + 1u;
            reset_lanes();
            state.cursor = 0.0;
            state.edge = 0.0;
            state.depth = UNREACHED_DEPTH;
            state.spent = 0u;
            state.flags = 0u;
            state.proven = 0u;
            state.row = NO_ROW;
        } else if ((state.flags & MARCH_STARTED) != 0u) {
            load_lanes(pixel);
        } else {
            reset_lanes();
        }
        state.epoch = epoch;
        let ndc = jittered_at(epoch, pixel, base_ndc(pixel));
        let resolution = resolve(pixel, ndc, frame.lens);
        let march = march_segment(pixel, resolution, epoch, &state);
        let finished = (state.flags & MARCH_DONE) != 0u;
        march_states[slot] = state;
        if (finished) {
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(march.depth, 0.0, 0.0, 0.0));
            if (march.proven) {
                atomicOr(&settle_states[slot], SETTLE_PROVEN | SETTLE_LANDED);
            } else {
                atomicOr(&settle_states[slot], SETTLE_BLOCKED | SETTLE_LANDED);
            }
        } else {
            store_march_lanes(pixel);
            store_lanes(pixel);
            textureStore(volume_write, pixel, vec4<f32>(march.depth, 0.0, 0.0, 0.0));
        }
    }
}
