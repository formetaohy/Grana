const LANE_EMPTY: f32 = -1.0e30;

fn empty_lane(channel: u32) -> vec4<f32> {
    let mode = channel_projection(channel);
    if (mode == PROJECTION_BLEND) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    if (mode == PROJECTION_SHADING) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(0.0, 0.0, 0.0, LANE_EMPTY);
}

fn resolve_lane(channel: u32, held: vec4<f32>) -> vec4<f32> {
    let mode = channel_projection(channel);
    if (mode == PROJECTION_BLEND) {
        return vec4<f32>(held.rgb, clamp(1.0 - held.a, 0.0, 1.0));
    }
    if (mode == PROJECTION_SHADING) {
        return held;
    }
    if (held.a <= 0.5 * LANE_EMPTY) {
        return vec4<f32>(0.0);
    }
    if (mode == PROJECTION_ADDITIVE) {
        return vec4<f32>(project_colour(channel, held.a), 0.0);
    }
    if (channel_categorical(channel)) {
        let alpha = clamp(held.a, 0.0, 1.0) * channel_opacity(channel);
        return vec4<f32>(held.rgb * alpha, alpha);
    }
    let value = held.a;
    let alpha = project_alpha(channel, value);
    return vec4<f32>(project_colour(channel, value) * alpha, alpha);
}
