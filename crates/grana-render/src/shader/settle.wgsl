const SETTLE_COVERAGE: f32 = 0.05;
const SETTLE_BEYOND: f32 = 1.0e6;
const SETTLE_SAMPLES: f32 = 16.0;
const SETTLE_DECAY_LOW: f32 = 0.5;
const SETTLE_DECAY_HIGH: f32 = 1.5;

fn covered(value: vec4<f32>) -> bool {
    return clamp(value.a, 0.0, 1.0) >= SETTLE_COVERAGE;
}

fn presented(value: vec4<f32>, exposure: f32) -> vec3<f32> {
    let coverage = clamp(value.a, 0.0, 1.0);
    let straight = max(value.rgb, vec3<f32>(0.0)) / max(coverage, 1.0e-4);
    return srgb_encode(aces(straight * exposure) * coverage);
}

fn drift_of(value: vec4<f32>, checkpoint: vec4<f32>, exposure: f32, codes: f32) -> f32 {
    let drift = abs(presented(checkpoint, exposure) - presented(value, exposure));
    return max(drift.x, max(drift.y, drift.z)) * codes;
}

fn estimated_error(drift: f32, previous: f32) -> f32 {
    if (drift <= 0.0) {
        return 0.0;
    }
    if (previous <= 0.0) {
        return drift * 2.4142136;
    }
    let decay = clamp(log2(previous / drift), SETTLE_DECAY_LOW, SETTLE_DECAY_HIGH);
    return drift / (pow(2.0, decay) - 1.0);
}

fn settle_error(
    value: vec4<f32>,
    statistics: vec4<f32>,
    checkpoint: vec4<f32>,
    previous: f32,
    settle: vec4<f32>,
) -> vec2<f32> {
    let counted = statistics.x;
    if (counted < SETTLE_SAMPLES || counted * 2.0 < settle.w) {
        return vec2<f32>(SETTLE_BEYOND, 0.0);
    }
    let drift = drift_of(value, checkpoint, settle.y, settle.x);
    return vec2<f32>(estimated_error(drift, previous), drift);
}
