const SETTLE_COVERAGE: f32 = 0.05;
const SETTLE_BEYOND: f32 = 1.0e6;

fn covered(value: vec4<f32>) -> bool {
    return clamp(value.a, 0.0, 1.0) >= SETTLE_COVERAGE;
}

fn presented(value: vec4<f32>, exposure: f32) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn settle_error(value: vec4<f32>, statistics: vec4<f32>, spread: vec4<f32>, settle: vec4<f32>) -> f32 {
    let counted = statistics.x;
    if (counted < 2.0) {
        return SETTLE_BEYOND;
    }
    let error = spread / sqrt(counted);
    let band = presented(value + error, settle.y);
    let base = presented(value, settle.y);
    let difference = abs(band - base);
    return max(difference.x, max(difference.y, difference.z)) * settle.x;
}