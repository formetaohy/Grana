use glam::Vec2;

const SEED: u32 = 0xe6fe3beb;
const DIRECTION: [u32; 32] = [
    0x00000001, 0x00000003, 0x00000005, 0x0000000f, 0x00000011, 0x00000033, 0x00000055, 0x000000ff,
    0x00000101, 0x00000303, 0x00000505, 0x00000f0f, 0x00001111, 0x00003333, 0x00005555, 0x0000ffff,
    0x00010001, 0x00030003, 0x00050005, 0x000f000f, 0x00110011, 0x00330033, 0x00550055, 0x00ff00ff,
    0x01010101, 0x03030303, 0x05050505, 0x0f0f0f0f, 0x11111111, 0x33333333, 0x55555555, 0xffffffff,
];

pub(crate) fn offset(index: u32, dimension_set: u32) -> Vec2 {
    let seed = SEED ^ hp_mix(dimension_set);
    let shuffled = reversed_bit_owen(index.reverse_bits(), seed ^ 0xf8ade99a);
    Vec2::new(
        sample(shuffled, 0, seed ^ 0xe0aaaf76),
        sample(shuffled, 1, seed ^ 0x94964d4e),
    )
}

fn sample(reversed_index: u32, dimension: u32, seed: u32) -> f32 {
    let mut result = 0u32;
    if dimension == 0 {
        result = reversed_index.reverse_bits();
    } else {
        let mut remaining = reversed_index;
        let mut index = 0u32;
        while remaining != 0 {
            let leading = remaining.leading_zeros();
            result ^= DIRECTION[(index + leading) as usize];
            index += leading + 1;
            remaining <<= leading;
            remaining <<= 1;
        }
    }
    let scrambled = reversed_bit_owen(result, seed).reverse_bits();
    scrambled as f32 * (1.0 / 4_294_967_808.0)
}

fn reversed_bit_owen(mut value: u32, seed: u32) -> u32 {
    value ^= value.wrapping_mul(0x3d20adea);
    value = value.wrapping_add(seed);
    value = value.wrapping_mul((seed >> 16) | 1);
    value ^= value.wrapping_mul(0x05526c56);
    value ^= value.wrapping_mul(0x53a22864);
    value
}

fn hp_mix(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x21f0aaad);
    value ^= value >> 15;
    value = value.wrapping_mul(0xd35a2d97);
    value ^= value >> 15;
    value ^ 0xe6fe3beb
}
