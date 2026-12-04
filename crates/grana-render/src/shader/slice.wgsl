fn slice_color(point: vec3<f32>) -> vec4<f32> {
    let voxel = volume_local(point) * frame.dims.xyz;
    let spot = volume_spot(voxel);
    if (spot.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
            continue;
        }
        let values = spot_fetch(pack, spot, voxel);
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_active(channel)) {
                continue;
            }
            let value = values[component];
            let extinction = channel_tau(channel, value);
            var alpha = channel_opacity(channel);
            if (channel_categorical(channel)) {
                alpha *= label_alpha(channel, value);
            } else {
                if (channel_empty(channel, value)) {
                    continue;
                }
                if (!channel_isosurface(channel) && !channel_maximum(channel)) {
                    alpha = 1.0 - exp(-extinction.a * alpha);
                }
            }
            if (alpha <= 0.0) {
                continue;
            }
            alpha = clamp(alpha, 0.0, 0.999);
            var color = extinction.rgb;
            if (channel_categorical(channel) && label_selected(channel, value) > 0.5) {
                color = mix(color, vec3<f32>(1.0, 0.86, 0.45), 0.55);
            }
            radiance += transmittance * alpha * color;
            transmittance *= 1.0 - alpha;
        }
    }
    return vec4<f32>(radiance, 1.0 - transmittance);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let ray = camera_ray(input.ndc - frame.jitter.xy, frame.lens);
    let crossing = slice_crossing(ray.origin, ray.direction);
    if (crossing.w < 0.5) {
        return vec4<f32>(0.0);
    }
    return slice_color(crossing.xyz);
}