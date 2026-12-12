use glam::Vec2;

const SEED: u32 = 0xe6fe3beb;

pub(crate) fn offset(index: u32, dimension_set: u32) -> Vec2 {
    let seed = SEED ^ hp_mix(dimension_set);
    let shuffled = shuffle(index, seed);
    Vec2::new(
        sample(shuffled, 0, seed ^ 0xe0aaaf76),
        sample(shuffled, 1, seed ^ 0x94964d4e),
    )
}

fn shuffle(index: u32, seed: u32) -> u32 {
    reversed_bit_owen(index.reverse_bits(), seed).reverse_bits()
}

fn sample(shuffled: u32, dimension: u32, seed: u32) -> f32 {
    let mut bits = 0u32;
    for column in 0..32u32 {
        bits ^= column_value(dimension, column) & 0u32.wrapping_sub((shuffled >> column) & 1);
    }
    let scrambled = reversed_bit_owen(bits.reverse_bits(), seed).reverse_bits();
    scrambled as f32 * (1.0 / 4_294_967_808.0)
}

fn column_value(dimension: u32, column: u32) -> u32 {
    const TABLE: [[u32; 32]; 5] = [
        [
            0x80000000, 0x40000000, 0x20000000, 0x10000000, 0x08000000, 0x04000000, 0x02000000,
            0x01000000, 0x00800000, 0x00400000, 0x00200000, 0x00100000, 0x00080000, 0x00040000,
            0x00020000, 0x00010000, 0x00008000, 0x00004000, 0x00002000, 0x00001000, 0x00000800,
            0x00000400, 0x00000200, 0x00000100, 0x00000080, 0x00000040, 0x00000020, 0x00000010,
            0x00000008, 0x00000004, 0x00000002, 0x00000001,
        ],
        [
            0x80000000, 0xc0000000, 0xa0000000, 0xf0000000, 0x88000000, 0xcc000000, 0xaa000000,
            0xff000000, 0x80800000, 0xc0c00000, 0xa0a00000, 0xf0f00000, 0x88880000, 0xcccc0000,
            0xaaaa0000, 0xffff0000, 0x80008000, 0xc000c000, 0xa000a000, 0xf000f000, 0x88008800,
            0xcc00cc00, 0xaa00aa00, 0xff00ff00, 0x80808080, 0xc0c0c0c0, 0xa0a0a0a0, 0xf0f0f0f0,
            0x88888888, 0xcccccccc, 0xaaaaaaaa, 0xffffffff,
        ],
        [
            0x80000000, 0x40000000, 0x60000000, 0xd0000000, 0xc8000000, 0x84000000, 0xb6000000,
            0x6d000000, 0x40800000, 0xc0400000, 0xd0600000, 0xb0d00000, 0x84c80000, 0x4c840000,
            0x6db60000, 0xdb6d0000, 0xc0008000, 0x80004000, 0xb0006000, 0x6000d000, 0x4c00c800,
            0xc8008400, 0xdb00b600, 0xb6006d00, 0x80c04080, 0x4080c040, 0x60b0d060, 0xd060b0d0,
            0xc84c84c8, 0x84c84c84, 0xb6db6db6, 0x6db6db6d,
        ],
        [
            0x80000000, 0xc0000000, 0x60000000, 0xb0000000, 0xc8000000, 0x4c000000, 0xb6000000,
            0xdb000000, 0x40800000, 0x80c00000, 0xd0600000, 0x60b00000, 0x84c80000, 0xc84c0000,
            0x6db60000, 0xb6db0000, 0xc0008000, 0x4000c000, 0xb0006000, 0xd000b000, 0x4c00c800,
            0x84004c00, 0xdb00b600, 0x6d00db00, 0x80c04080, 0xc04080c0, 0x60b0d060, 0xb0d060b0,
            0xc84c84c8, 0x4c84c84c, 0xb6db6db6, 0xdb6db6db,
        ],
        [
            0x80000000, 0x40000000, 0x60000000, 0xd0000000, 0xc8000000, 0x24000000, 0xb6000000,
            0x15000000, 0xe0800000, 0x90400000, 0xa8600000, 0xf4d00000, 0x7ec80000, 0x31240000,
            0x56360000, 0x85550000, 0x48008000, 0x64004000, 0xd6006000, 0xc500d000, 0x2880c800,
            0xb4402400, 0x1e60b600, 0xe1d01500, 0x9e48e080, 0xa1649040, 0xfe56a860, 0x7185f4d0,
            0x36c8fec8, 0x55247124, 0x80363636, 0x40555555,
        ],
    ];
    TABLE[dimension as usize][column as usize]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical_row(coefficients: &[bool], seeds: &[u64]) -> [u32; 32] {
        let degree = seeds.len();
        let mut ints: Vec<u64> = seeds.to_vec();
        while ints.len() < 32 {
            let at = ints.len();
            let mut value = (ints[at - degree] << degree) ^ ints[at - degree];
            for step in 1..degree {
                if coefficients[step - 1] {
                    value ^= ints[at - step] << step;
                }
            }
            ints.push(value);
        }
        let mut row = [0u32; 32];
        for (column, value) in ints.iter().enumerate() {
            row[column] = (value << (31 - column)) as u32;
        }
        row
    }

    #[test]
    fn dimension_five_matches_the_canonical_sobol_recurrence() {
        let expected = canonical_row(&[false, false, true], &[1, 1, 3, 13]);
        for column in 0..32u32 {
            assert_eq!(
                column_value(4, column),
                expected[column as usize],
                "column {column}"
            );
        }
    }

    #[test]
    fn every_direction_column_starts_with_its_seed_bit() {
        for dimension in 0..5u32 {
            assert_eq!(
                column_value(dimension, 0),
                0x80000000,
                "dimension {dimension} leads with a half"
            );
        }
    }
}
