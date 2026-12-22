const NOISE_SIDE: u32 = 64u;

fn blue_noise(pixel: vec2<i32>) -> f32 {
    let cell = pixel & vec2<i32>(i32(NOISE_SIDE) - 1);
    return blue[u32(cell.y) * NOISE_SIDE + u32(cell.x)];
}
