const PROJECTION_MAXIMUM: u32 = 0u;
const PROJECTION_BLEND: u32 = 1u;
const PROJECTION_SHADING: u32 = 2u;

const LABEL_ISOVALUE: f32 = 0.5;

fn project_colour(channel: u32, value: f32) -> vec3<f32> {
    return channel_tau(channel, value).rgb;
}

fn categorical_colour(channel: u32, label: u32) -> vec3<f32> {
    var color = label_colour(channel, label);
    if (label_selected(channel, label) > 0.5) {
        color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
    }
    return color;
}

fn project_alpha(channel: u32, value: f32) -> f32 {
    return clamp((1.0 - exp(-channel_tau(channel, value).a)) * channel_opacity(channel), 0.0, 1.0);
}

fn categorical_alpha(channel: u32, label: u32) -> f32 {
    return clamp((1.0 - exp(-label_tau(label))) * channel_opacity(channel), 0.0, 1.0);
}

fn project_step_alpha(channel: u32, value: f32, advance: f32) -> f32 {
    return clamp(
        1.0 - exp(-channel_tau(channel, value).a * channel_opacity(channel) * advance),
        0.0,
        1.0,
    );
}

fn categorical_step_alpha(channel: u32, label: u32, advance: f32) -> f32 {
    return clamp(
        1.0 - exp(-label_tau(label) * channel_opacity(channel) * advance),
        0.0,
        1.0,
    );
}
