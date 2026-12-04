pub const SIDE: u32 = 64;
pub const WGSL: &str = include_str!("noise.wgsl");

include!(concat!(env!("OUT_DIR"), "/pattern.rs"));

pub fn texel(x: u32, y: u32) -> f32 {
    values()[((y % SIDE) as usize) * SIDE as usize + (x % SIDE) as usize] - 0.5
}

pub fn values() -> &'static [f32] {
    &VALUES
}
