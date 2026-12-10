fn slice_color(point: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    let voxel = volume_local(point) * frame.dims.xyz;
    let measure = level_measure(voxel, direction);
    let coin = level_coin(sample_seed(vec2<i32>(0)), voxel);
    let rank = u32(clamp(floor(measure + coin * LEVEL_UNION_WIDTH), 0.0, f32(window_count()) - 0.5));
    let spot = volume_spot(voxel, rank);
    if (spot.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    var gathered: array<f32, CHANNEL_LIMIT>;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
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
        let value = gathered[channel];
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
    return vec4<f32>(radiance, 1.0 - transmittance);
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
