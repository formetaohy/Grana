const PEAK_UNSET: u32 = 0u;

const PEAK_MAXIMUM: u32 = 0x7f7ffffeu;

fn peak_encode(value: f32) -> u32 {
    return min(bitcast<u32>(max(value, 0.0)), PEAK_MAXIMUM) + 1u;
}

fn peak_decode(bits: u32) -> f32 {
    if (bits == PEAK_UNSET) {
        return -1.0;
    }
    return bitcast<f32>(bits - 1u);
}

fn peak_apply(
    radiance: vec3<f32>,
    transmittance: f32,
    peaks: array<f32, CHANNEL_LIMIT>,
) -> vec4<f32> {
    var color = radiance;
    var held = transmittance;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_peak(channel) || peaks[channel] < 0.0) {
            continue;
        }
        let opacity = channel_opacity(channel);
        color += held * opacity * channel_tau(channel, peaks[channel]).rgb;
        held *= 1.0 - opacity;
    }
    return vec4<f32>(color, 1.0 - held);
}
