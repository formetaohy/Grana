struct Control {
    x: u32,
    y: u32,
    z: u32,
    count: u32,
}

const MARCH_TILE: u32 = 64u;

fn wavefront_pixel_count() -> u32 {
    return u32(frame.viewport.z + 0.5) * u32(frame.viewport.w + 0.5);
}

fn wavefront_pixel(slot: u32) -> vec2<i32> {
    let width = u32(frame.viewport.z + 0.5);
    let local = vec2<u32>(slot % width, slot / width);
    return vec2<i32>(frame.viewport.xy + vec2<f32>(local));
}
