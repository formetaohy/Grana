@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> ResolvedSurface {
    let base = vec2<i32>(floor(position.xy)) * SURFACE_SCALE;
    let object = nearest_object(base);
    if (object.known) {
        return ResolvedSurface(surface_value(object, SURFACE_OBJECT));
    }
    return ResolvedSurface(surface_value(volume_surface_at(base), SURFACE_VOLUME));
}
