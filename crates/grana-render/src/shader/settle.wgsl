const SETTLE_BEYOND: f32 = 1.0e6;
const SETTLE_STREAM: f32 = 32.0;

const SETTLE_LIVE: f32 = 0.0;
const SETTLE_CANDIDATE: f32 = 1.0;
const SETTLE_FROZEN: f32 = 2.0;

fn presented(value: vec4<f32>, exposure: f32) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn split_error(
    first: vec4<f32>,
    second: vec4<f32>,
    exposure: f32,
    codes: f32,
) -> f32 {
    let spread = abs(presented(first, exposure) - presented(second, exposure));
    return max(spread.x, max(spread.y, spread.z)) * codes * 0.5;
}

fn measurable(count_first: f32, count_second: f32) -> bool {
    return min(count_first, count_second) >= SETTLE_STREAM;
}
