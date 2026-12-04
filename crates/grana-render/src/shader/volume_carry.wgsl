@group(4) @binding(0) var carry_radiance: texture_2d<f32>;
@group(4) @binding(1) var carry_surface: texture_2d<f32>;
@group(4) @binding(2) var carry_normal: texture_2d<f32>;
@group(4) @binding(3) var carry_ambient: texture_2d<f32>;
@group(4) @binding(4) var<storage, read_write> sweep_state: array<u32>;

fn read_carry(pixel: vec2<i32>) -> March {
    let radiance = textureLoad(carry_radiance, pixel, 0);
    let surface = textureLoad(carry_surface, pixel, 0);
    return March(
        radiance.rgb,
        textureLoad(carry_ambient, pixel, 0).rgb,
        1.0 - radiance.a,
        surface.xy,
        textureLoad(carry_normal, pixel, 0),
        NO_ROW,
        false,
    );
}
