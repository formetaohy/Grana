fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped * 12.92;
    let high = 1.055 * pow(clamped, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, clamped <= vec3<f32>(0.0031308));
}

fn srgb_decode(encoded: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = clamped / 12.92;
    let high = pow((clamped + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, clamped <= vec3<f32>(0.04045));
}

fn aces(radiance: vec3<f32>) -> vec3<f32> {
    let toe = 0.03;
    let shoulder = 2.43;
    let offset = 0.59;
    let bias = 0.14;
    let slope = 2.51;
    return clamp(
        (radiance * (slope * radiance + toe)) / (radiance * (shoulder * radiance + offset) + bias),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}
