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

struct Gains {
    rgb: vec3<f32>,
    alpha: vec3<f32>,
}

fn presented_gains(mean: vec4<f32>, exposure: f32, transparent: bool) -> Gains {
    let coverage = clamp(mean.a, 0.0, 1.0);
    let denom = max(coverage, 1.0e-4);
    let scale = select(coverage, 1.0, transparent);
    let straight = max(mean.rgb, vec3<f32>(0.0)) / denom;
    let x = straight * exposure;
    let numerator = x * (2.51 * x + 0.03);
    let denominator = x * (2.43 * x + 0.59) + 0.14;
    let unclamped = numerator / denominator;
    let filmic = ((2.0 * 2.51 * x + 0.03) * denominator - numerator * (2.0 * 2.43 * x + 0.59))
        / (denominator * denominator);
    let aces_derivative = select(
        vec3<f32>(0.0),
        filmic,
        (mean.rgb > vec3<f32>(0.0)) & (unclamped >= vec3<f32>(0.0)) & (unclamped <= vec3<f32>(1.0)),
    );
    let filmic_clamped = clamp(unclamped, vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = filmic_clamped * scale;
    let clamped = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let srgb_derivative = select(
        vec3<f32>(12.92),
        (1.055 / 2.4) * pow(clamped, vec3<f32>(1.0 / 2.4 - 1.0)),
        clamped > vec3<f32>(0.0031308),
    );
    let rgb_gain = srgb_derivative * aces_derivative * scale * exposure / denom;
    let coverage_slope = select(0.0, 1.0, mean.a > 0.0 && mean.a < 1.0);
    let denom_slope = select(0.0, 1.0, mean.a > 1.0e-4 && mean.a < 1.0);
    let scale_slope = select(coverage_slope, 0.0, transparent);
    let alpha_gain = srgb_derivative
        * (aces_derivative * (-x / denom * denom_slope) * scale + filmic_clamped * scale_slope);
    return Gains(rgb_gain, alpha_gain);
}

fn weighted_variance(
    mean: vec4<f32>,
    square: vec4<f32>,
    cross: vec3<f32>,
    count: f32,
    exposure: f32,
    transparent: bool,
) -> vec3<f32> {
    let gains = presented_gains(mean, exposure, transparent);
    let variance_rgb = max(square.rgb - mean.rgb * mean.rgb, vec3<f32>(0.0));
    let variance_alpha = max(square.a - mean.a * mean.a, 0.0);
    let covariance = cross - mean.rgb * mean.a;
    let quadratic = gains.rgb * gains.rgb * variance_rgb
        + 2.0 * gains.rgb * gains.alpha * covariance
        + gains.alpha * gains.alpha * variance_alpha;
    return count * max(quadratic, vec3<f32>(0.0));
}

fn channel_evidence(mean: vec3<f32>, square: vec3<f32>, count: f32) -> f32 {
    let effective = select(
        vec3<f32>(0.0),
        count * mean * mean / square,
        square > vec3<f32>(0.0),
    );
    return min(effective.x, min(effective.y, effective.z));
}

fn evidenced(
    first: vec4<f32>,
    second: vec4<f32>,
    first_square: vec3<f32>,
    second_square: vec3<f32>,
    count_first: f32,
    count_second: f32,
    codes: f32,
    tolerance: f32,
) -> bool {
    let effective = min(
        channel_evidence(first.rgb, first_square, count_first),
        channel_evidence(second.rgb, second_square, count_second),
    );
    return effective >= SETTLE_EVIDENCE || (count_first + count_second) * tolerance >= 2.0 * codes;
}

fn standard_error(
    first: vec4<f32>,
    second: vec4<f32>,
    first_square: vec4<f32>,
    first_cross: vec3<f32>,
    second_square: vec4<f32>,
    second_cross: vec3<f32>,
    count_first: f32,
    count_second: f32,
    exposure: f32,
    codes: f32,
    transparent: bool,
) -> f32 {
    let total = count_first + count_second;
    if (total <= 0.0) {
        return 1.0e30;
    }
    let weighted = weighted_variance(first, first_square, first_cross, count_first, exposure, transparent)
        + weighted_variance(second, second_square, second_cross, count_second, exposure, transparent);
    let per_channel = codes * sqrt(weighted) / total;
    return max(per_channel.x, max(per_channel.y, per_channel.z));
}
