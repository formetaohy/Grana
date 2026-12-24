fn slice_color(point: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    let voxel = volume_local(point) * frame.dims.xyz;
    let measure = level_measure(voxel, direction);
    let spot = volume_spot(voxel, level_rank(measure));
    if (spot.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    var opaque = false;
    var gathered: array<f32, CHANNEL_LIMIT>;
    var labels_gathered: array<u32, CHANNEL_LIMIT>;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
            continue;
        }
        let first = pack_channel(pack, 0u);
        if (first != CHANNEL_NONE && channel_categorical(first)) {
            labels_gathered[first] = spot_label(pack, spot, voxel);
            continue;
        }
        let values = spot_blend(pack, spot, voxel);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack_channel(pack, component);
            if (channel != CHANNEL_NONE) {
                gathered[channel] = values[component];
            }
        }
    }
    for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
        if (!channel_active(channel)) {
            continue;
        }
        if (channel_categorical(channel)) {
            let label = labels_gathered[channel];
            if (label == 0u) {
                continue;
            }
            var alpha = label_alpha(channel, label) * channel_opacity(channel);
            if (alpha <= 0.0) {
                continue;
            }
            alpha = clamp(alpha, 0.0, 0.999);
            let color = categorical_colour(channel, label);
            radiance += transmittance * alpha * color;
            transmittance *= 1.0 - alpha;
            continue;
        }
        let value = gathered[channel];
        if (channel_projection(channel) == PROJECTION_ADDITIVE) {
            radiance += project_colour(channel, value);
            opaque = true;
            continue;
        }
        if (channel_empty(channel, value)) {
            continue;
        }
        var alpha = project_alpha(channel, value);
        if (alpha <= 0.0) {
            continue;
        }
        alpha = clamp(alpha, 0.0, 0.999);
        let color = project_colour(channel, value);
        radiance += transmittance * alpha * color;
        transmittance *= 1.0 - alpha;
    }
    return vec4<f32>(radiance, select(1.0 - transmittance, 1.0, opaque));
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(input.clip_position.xy);
    let ray = camera_ray(jittered(pixel, input.ndc), frame.lens);
    let crossing = slice_crossing(ray.origin, ray.direction);
    if (crossing.w < 0.5) {
        return vec4<f32>(0.0);
    }
    return slice_color(crossing.xyz, ray.direction);
}
