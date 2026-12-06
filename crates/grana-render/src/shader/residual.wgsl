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
@group(0) @binding(4) var mask: texture_storage_2d<r32uint, write>;
@group(0) @binding(5) var<storage, read_write> tally: Tally;

const VISIBLE_COVERAGE: f32 = 0.05;
const QUANTUM: f32 = 256.0;
const BEYOND: f32 = 1.0e6;
const SETTLED: u32 = 1u;

fn presented(value: vec4<f32>, exposure: f32) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn residual(value: vec4<f32>, error: vec4<f32>, exposure: f32) -> f32 {
    let band = presented(value + error, exposure);
    let base = presented(value, exposure);
    let difference = abs(band - base);
    return max(difference.x, max(difference.y, difference.z)) * limit.scale.x;
}

@compute @workgroup_size(8, 8)
fn gauge(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = limit.region.xy + id.xy;
    if (at.x >= limit.region.x + limit.region.z || at.y >= limit.region.y + limit.region.w) {
        return;
    }
    let pixel = vec2<i32>(at);
    let value = textureLoad(mean, pixel, 0);
    let counted = textureLoad(statistics, pixel, 0).x;
    let covered = clamp(value.a, 0.0, 1.0) >= VISIBLE_COVERAGE;
    var error = BEYOND;
    if (covered && counted >= 2.0) {
        error = residual(value, textureLoad(spread, pixel, 0) / sqrt(counted), limit.scale.y);
    }
    let settled = !covered || error <= limit.scale.z;
    textureStore(mask, at, vec4<u32>(select(0u, SETTLED, settled), 0u, 0u, 0u));
    if (!settled) {
        atomicAdd(&tally.live, 1u);
        atomicMax(&tally.worst, u32(round(clamp(error, 0.0, BEYOND) * QUANTUM)));
    }
}
