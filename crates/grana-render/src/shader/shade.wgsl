@group(6) @binding(0) var shadow_tau: texture_3d<f32>;
@group(6) @binding(1) var shadow_sampler: sampler;
@group(6) @binding(3) var shadow_objects: texture_depth_2d;
@group(6) @binding(4) var shadow_compare: sampler_comparison;

struct Lighting {
    ambient: vec3<f32>,
    direct: vec3<f32>,
}

fn sample_normal(spot: Spot, raw_gradient: vec3<f32>) -> vec4<f32> {
    let gradient = volume_gradient(raw_gradient * spot.scale);
    if (dot(gradient, gradient) <= 1.0e-12) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(normalize(-gradient), 1.0);
}

fn voxel_span(direction: vec3<f32>) -> f32 {
    let rate = length(volume_rate(direction) * frame.dims.xyz);
    return 1.0 / max(rate, 1.0e-6);
}

fn volume_lighting(albedo: vec3<f32>, sampled: vec4<f32>, world: vec3<f32>) -> Lighting {
    if (sampled.w < 0.5) {
        return Lighting(albedo, vec3<f32>(0.0));
    }
    var normal = sampled.xyz;
    if (dot(normal, frame.light.xyz) < 0.0) {
        normal = -normal;
    }
    let strength = clamp(frame.march.y, 0.0, 1.0);
    var visibility = 1.0;
    if (strength > 0.0) {
        let lift = max(frame.light_reach.z, voxel_span(normal));
        let lifted = world + normal * lift;
        let sun = sun_transmittance(
            shadow_coordinate(frame.light_view, lifted),
            shadow_bias(frame.light_reach, normal, frame.light.xyz),
        );
        visibility = mix(1.0, sun, strength);
    }
    let cosine = max(dot(normal, frame.light.xyz), 0.0);
    return Lighting(
        albedo * (frame.shading.x * scene_environment(normal)),
        albedo * (frame.shading.y * cosine * visibility),
    );
}