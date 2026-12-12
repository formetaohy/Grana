fn reversed_bit_owen(input: u32, seed: u32) -> u32 {
    var value = input;
    value ^= value * 0x3d20adeau;
    value += seed;
    value *= (seed >> 16u) | 1u;
    value ^= value * 0x05526c56u;
    value ^= value * 0x53a22864u;
    return value;
}

fn sz_shuffle(index: u32, seed: u32) -> u32 {
    return reverseBits(reversed_bit_owen(reverseBits(index), seed));
}

fn sz_column(dimension: u32, column: u32) -> u32 {
    let table = array<u32, 160>(
        0x80000000u, 0x40000000u, 0x20000000u, 0x10000000u,
        0x08000000u, 0x04000000u, 0x02000000u, 0x01000000u,
        0x00800000u, 0x00400000u, 0x00200000u, 0x00100000u,
        0x00080000u, 0x00040000u, 0x00020000u, 0x00010000u,
        0x00008000u, 0x00004000u, 0x00002000u, 0x00001000u,
        0x00000800u, 0x00000400u, 0x00000200u, 0x00000100u,
        0x00000080u, 0x00000040u, 0x00000020u, 0x00000010u,
        0x00000008u, 0x00000004u, 0x00000002u, 0x00000001u,
        0x80000000u, 0xc0000000u, 0xa0000000u, 0xf0000000u,
        0x88000000u, 0xcc000000u, 0xaa000000u, 0xff000000u,
        0x80800000u, 0xc0c00000u, 0xa0a00000u, 0xf0f00000u,
        0x88880000u, 0xcccc0000u, 0xaaaa0000u, 0xffff0000u,
        0x80008000u, 0xc000c000u, 0xa000a000u, 0xf000f000u,
        0x88008800u, 0xcc00cc00u, 0xaa00aa00u, 0xff00ff00u,
        0x80808080u, 0xc0c0c0c0u, 0xa0a0a0a0u, 0xf0f0f0f0u,
        0x88888888u, 0xccccccccu, 0xaaaaaaaau, 0xffffffffu,
        0x80000000u, 0x40000000u, 0x60000000u, 0xd0000000u,
        0xc8000000u, 0x84000000u, 0xb6000000u, 0x6d000000u,
        0x40800000u, 0xc0400000u, 0xd0600000u, 0xb0d00000u,
        0x84c80000u, 0x4c840000u, 0x6db60000u, 0xdb6d0000u,
        0xc0008000u, 0x80004000u, 0xb0006000u, 0x6000d000u,
        0x4c00c800u, 0xc8008400u, 0xdb00b600u, 0xb6006d00u,
        0x80c04080u, 0x4080c040u, 0x60b0d060u, 0xd060b0d0u,
        0xc84c84c8u, 0x84c84c84u, 0xb6db6db6u, 0x6db6db6du,
        0x80000000u, 0xc0000000u, 0x60000000u, 0xb0000000u,
        0xc8000000u, 0x4c000000u, 0xb6000000u, 0xdb000000u,
        0x40800000u, 0x80c00000u, 0xd0600000u, 0x60b00000u,
        0x84c80000u, 0xc84c0000u, 0x6db60000u, 0xb6db0000u,
        0xc0008000u, 0x4000c000u, 0xb0006000u, 0xd000b000u,
        0x4c00c800u, 0x84004c00u, 0xdb00b600u, 0x6d00db00u,
        0x80c04080u, 0xc04080c0u, 0x60b0d060u, 0xb0d060b0u,
        0xc84c84c8u, 0x4c84c84cu, 0xb6db6db6u, 0xdb6db6dbu,
        0x80000000u, 0x40000000u, 0x60000000u, 0xd0000000u,
        0xc8000000u, 0x24000000u, 0xb6000000u, 0x15000000u,
        0xe0800000u, 0x90400000u, 0xa8600000u, 0xf4d00000u,
        0x7ec80000u, 0x31240000u, 0x56360000u, 0x85550000u,
        0x48008000u, 0x64004000u, 0xd6006000u, 0xc500d000u,
        0x2880c800u, 0xb4402400u, 0x1e60b600u, 0xe1d01500u,
        0x9e48e080u, 0xa1649040u, 0xfe56a860u, 0x7185f4d0u,
        0x36c8fec8u, 0x55247124u, 0x80363636u, 0x40555555u,
    );
    return table[dimension * 32u + column];
}

fn sample_shuffled(seed: u32) -> u32 {
    return sz_shuffle(frame.tag.y, seed);
}

fn sz_sample(shuffled: u32, dimension: u32, seed: u32) -> f32 {
    var bits = 0u;
    for (var column = 0u; column < 32u; column += 1u) {
        bits ^= sz_column(dimension, column) & (0u - ((shuffled >> column) & 1u));
    }
    let scrambled = reverseBits(reversed_bit_owen(reverseBits(bits), seed));
    return f32(scrambled) * (1.0 / 4294967808.0);
}
