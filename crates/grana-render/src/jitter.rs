use glam::Vec2;

const RADICAL: [u32; 2] = [2, 3];

pub(crate) fn offset(index: u32) -> Vec2 {
    Vec2::new(halton(index, RADICAL[0]), halton(index, RADICAL[1]))
}

fn halton(index: u32, base: u32) -> f32 {
    let mut fraction = 1.0;
    let mut value = 0.0;
    let mut remaining = index;
    while remaining > 0 {
        fraction /= base as f32;
        value += fraction * (remaining % base) as f32;
        remaining /= base;
    }
    value
}
