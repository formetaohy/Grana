fn slice_color(point: vec3<f32>, direction: vec3<f32>) -> vec4<f32> {
    let voxel = volume_local(point) * frame.dims.xyz;
    let pair = level_pair(level_measure(voxel, direction, frame.slice_view.x * 2.0));
    let base = u32(pair.x);
    let count = window_count();
    var fine = volume_spot(voxel, base);
    var coarse = volume_spot(voxel, min(base + 1u, count - 1u));
    var weight = pair.y;
    if (base + 1u >= count || fine.kind != SPOT_DATA) {
        fine = coarse;
        weight = 0.0;
    } else if (coarse.kind != SPOT_DATA) {
        weight = 0.0;
    }
    if (fine.kind != SPOT_DATA) {
        return vec4<f32>(0.0);
    }
    var radiance = vec3<f32>(0.0);
    var transmittance = 1.0;
    for (var pack = 0u; pack < PACK_LIMIT; pack += 1u) {
        if (!pack_active(pack)) {
            continue;
        }
        var values = vec4<f32>(0.0);
        if (fine.kind == SPOT_DATA) {
            values = spot_blend(pack, fine, voxel);
        }
        if (weight > 0.0 && coarse.kind == SPOT_DATA) {
            values = mix(values, spot_blend(pack, coarse, voxel), weight);
        }
        for (var component = 0u; component < PACK; component += 1u) {
            let channel = pack * PACK + component;
            if (!channel_active(channel)) {
                continue;
            }
            let value = values[component];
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
