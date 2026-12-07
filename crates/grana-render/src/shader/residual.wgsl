struct Limit {
    region: vec4<u32>,
    scale: vec4<f32>,
}

struct Tally {
    live: atomic<u32>,
    worst: atomic<u32>,
}

@group(0) @binding(0) var<uniform> limit: Limit;
@group(0) @binding(1) var mean: texture_2d<f32>;
@group(0) @binding(2) var statistics: texture_2d<f32>;
@group(0) @binding(3) var spread: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> tally: Tally;

const QUANTUM: f32 = 256.0;

@compute @workgroup_size(8, 8)
fn gauge(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = limit.region.xy + id.xy;
    if (at.x >= limit.region.x + limit.region.z || at.y >= limit.region.y + limit.region.w) {
        return;
    }
    let pixel = vec2<i32>(at);
    let value = textureLoad(mean, pixel, 0);
    let held = textureLoad(statistics, pixel, 0);
    let error = settle_error(value, held, textureLoad(spread, pixel, 0), limit.scale);
    let settled = !covered(value) || error <= limit.scale.z;
    if (!settled) {
        atomicAdd(&tally.live, 1u);
        atomicMax(&tally.worst, u32(round(clamp(error, 0.0, SETTLE_BEYOND) * QUANTUM)));
    }
}