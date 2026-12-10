fn presented(value: vec4<f32>, exposure: f32, transparent: bool) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    if (transparent) {
        return clamp(srgb_encode(aces(straight * exposure)), vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn split_error(
    first: vec4<f32>,
    second: vec4<f32>,
    exposure: f32,
    codes: f32,
    transparent: bool,
) -> f32 {
    let spread = abs(presented(first, exposure, transparent) - presented(second, exposure, transparent));
    return max(spread.x, max(spread.y, spread.z)) * codes * 0.5;
}

fn measurable(count_first: f32, count_second: f32) -> bool {
    return min(count_first, count_second) >= SETTLE_STREAM;
}
