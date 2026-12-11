struct Limit {
    region: vec4<u32>,
    scale: vec4<f32>,
    flags: vec4<f32>,
}

struct Tally {
    live: atomic<u32>,
    worst: atomic<u32>,
    frozen: atomic<u32>,
    pad: atomic<u32>,
}

@group(0) @binding(0) var<uniform> limit: Limit;
@group(0) @binding(1) var mean_first: texture_2d<f32>;
@group(0) @binding(2) var<storage, read> settle_states: array<u32>;
@group(0) @binding(3) var mean_second: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> tally: Tally;
@group(0) @binding(5) var<storage, read> stream_counts: array<u32>;
@group(0) @binding(6) var<storage, read> stream_squares: array<vec4<f32>>;

const QUANTUM: f32 = 256.0;

const COUNT_LIMIT: u32 = 0xffffu;

fn stream_count(slot: u32, stream: u32) -> u32 {
    let counts = stream_counts[slot];
    return (counts >> (stream * 16u)) & COUNT_LIMIT;
}

@compute @workgroup_size(8, 8)
fn gauge(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = limit.region.xy + id.xy;
    if (at.x >= limit.region.x + limit.region.z || at.y >= limit.region.y + limit.region.w) {
        return;
    }
    let local = at - limit.region.xy;
    let slot = local.y * limit.region.z + local.x;
    let pixel = vec2<i32>(at);
    let state = settle_states[slot];
    if ((state & SETTLE_STATE_MASK) >= SETTLE_FROZEN) {
        atomicAdd(&tally.frozen, 1u);
        return;
    }
    let first = textureLoad(mean_first, pixel, 0);
    let second = textureLoad(mean_second, pixel, 0);
    if (measurable(f32(stream_count(slot, 0u)), f32(stream_count(slot, 1u)))) {
        let error = split_error(first, second, limit.scale.y, limit.scale.x, limit.flags.x > 0.5);
        if (error <= limit.scale.z) {
            let mass = max(first.a, second.a);
            let error_estimate = standard_error(
                first,
                second,
                stream_squares[slot * 4u],
                stream_squares[slot * 4u + 1u].rgb,
                stream_squares[slot * 4u + 2u],
                stream_squares[slot * 4u + 3u].rgb,
                f32(stream_count(slot, 0u)),
                f32(stream_count(slot, 1u)),
                limit.scale.y,
                limit.scale.x,
                limit.flags.x > 0.5,
            );
            let seen = evidenced(
                first,
                second,
                stream_squares[slot * 4u].rgb,
                stream_squares[slot * 4u + 2u].rgb,
                f32(stream_count(slot, 0u)),
                f32(stream_count(slot, 1u)),
                limit.scale.x,
                limit.scale.z,
            );
            if (seen && (mass <= 0.0 || error_estimate <= limit.scale.z)) {
                return;
            }
        }
        atomicMax(&tally.worst, u32(round(clamp(error, 0.0, SETTLE_BEYOND) * QUANTUM)));
    }
    atomicAdd(&tally.live, 1u);
}
