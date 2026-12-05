struct Limit {
    region: vec4<u32>,
    scale: vec4<f32>,
}

@group(0) @binding(0) var<uniform> limit: Limit;
@group(0) @binding(1) var resolved: texture_2d<f32>;
@group(0) @binding(2) var odd: texture_2d<f32>;
@group(0) @binding(3) var statistics: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> bins: array<atomic<u32>, 64>;

const BINS: u32 = 64u;
const TOP: u32 = 63u;
const COVERAGE_FLOOR: f32 = 0.05;
const LEVELS: f32 = 255.0;

fn presented(rgb: vec3<f32>, coverage: f32, exposure: f32) -> vec3<f32> {
    let straight = max(rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    return srgb_encode(aces(straight * exposure) * coverage);
}

@compute @workgroup_size(8, 8)
fn reduce(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = limit.region.xy + id.xy;
    let far = limit.region.xy + limit.region.zw;
    if (at.x >= far.x || at.y >= far.y) {
        return;
    }
    let pixel = vec2<i32>(at);
    let sample = textureLoad(resolved, pixel, 0);
    let coverage = clamp(sample.a, 0.0, 1.0);
    if (coverage < COVERAGE_FLOOR) {
        return;
    }
    let counts = textureLoad(statistics, pixel, 0).xy;
    let factor = sqrt(max(counts.x / max(counts.y, 1.0) - 1.0, 0.0));
    let pair = textureLoad(odd, pixel, 0);
    let difference = abs(
        presented(sample.rgb, coverage, limit.scale.y)
            - presented(pair.rgb, coverage, limit.scale.y),
    );
    let sigma = max(difference.x, max(difference.y, difference.z)) * LEVELS * factor;
    let bin = min(u32(clamp(sigma / limit.scale.x, 0.0, 1.0) * f32(BINS)), TOP);
    atomicAdd(&bins[bin], 1u);
}
