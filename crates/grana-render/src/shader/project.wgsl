fn project_colour(channel: u32, value: f32) -> vec3<f32> {
    var color = channel_tau(channel, value).rgb;
    if (channel_categorical(channel) && label_selected(channel, value) > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn project_alpha(channel: u32, value: f32) -> f32 {
    let opacity = channel_opacity(channel);
    if (channel_categorical(channel)) {
        return clamp(label_alpha(channel, value) * opacity, 0.0, 1.0);
    }
    return clamp((1.0 - exp(-channel_tau(channel, value).a)) * opacity, 0.0, 1.0);
}

fn project_wins(channel: u32, value: f32, held: f32) -> bool {
    if (!channel_active(channel) || project_alpha(channel, value) <= 0.0) {
        return false;
    }
    if (channel_categorical(channel)) {
        return held < 0.0;
    }
    return value > held;
}

fn project_apply(values: array<f32, CHANNEL_LIMIT>) -> vec4<f32> {
    var colour = vec3<f32>(0.0);
    var held = 1.0;
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        let value = values[channel];
        if (value < 0.0) {
            continue;
        }
        let alpha = project_alpha(channel, value);
        colour += held * alpha * project_colour(channel, value);
        held *= 1.0 - alpha;
    }
    return vec4<f32>(colour, 1.0 - held);
}
