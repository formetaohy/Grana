const LABEL_SHINE: f32 = 24.0;
const LABEL_SPECULAR: f32 = 0.22;

fn label_shaded(albedo: vec3<f32>, alpha: f32, normal: vec3<f32>, position: vec3<f32>) -> vec4<f32> {
    let view = view_direction(position);
    let facing = select(normal, -normal, dot(normal, view) < 0.0);
    let key = max(dot(facing, frame.light.xyz), 0.0);
    let half = normalize(frame.light.xyz + view);
    let sheen = pow(max(dot(facing, half), 0.0), LABEL_SHINE);
    let radiance = albedo * (frame.shading.x + frame.shading.y * key)
        + vec3<f32>(LABEL_SPECULAR * sheen * frame.shading.y);
    return vec4<f32>(radiance * alpha, alpha);
}
