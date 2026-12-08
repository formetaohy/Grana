struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) ndc: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    let corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var output: VertexOutput;
    output.clip_position = vec4<f32>(corners[index], 0.0, 1.0);
    output.ndc = corners[index];
    return output;
}

fn pcg2d(input: vec2<u32>) -> vec2<u32> {
    var v = input * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u, 16u);
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v ^= v >> vec2<u32>(16u, 16u);
    return v;
}

fn hp_mix(input: u32) -> u32 {
    var value = input;
    value ^= value >> 16u;
    value *= 0x21f0aaadu;
    value ^= value >> 15u;
    value *= 0xd35a2d97u;
    value ^= value >> 15u;
    return value ^ 0xe6fe3bebu;
}

fn reversed_bit_owen(input: u32, seed: u32) -> u32 {
    var value = input;
    value ^= value * 0x3d20adeau;
    value += seed;
    value *= (seed >> 16u) | 1u;
    value ^= value * 0x05526c56u;
    value ^= value * 0x53a22864u;
    return value;
}

fn sobol_direction(index: u32) -> u32 {
    let direction = array<u32, 32>(
        0x00000001u, 0x00000003u, 0x00000005u, 0x0000000fu,
        0x00000011u, 0x00000033u, 0x00000055u, 0x000000ffu,
        0x00000101u, 0x00000303u, 0x00000505u, 0x00000f0fu,
        0x00001111u, 0x00003333u, 0x00005555u, 0x0000ffffu,
        0x00010001u, 0x00030003u, 0x00050005u, 0x000f000fu,
        0x00110011u, 0x00330033u, 0x00550055u, 0x00ff00ffu,
        0x01010101u, 0x03030303u, 0x05050505u, 0x0f0f0f0fu,
        0x11111111u, 0x33333333u, 0x55555555u, 0xffffffffu,
    );
    return direction[index];
}

fn sobol_dimension1(input: u32) -> u32 {
    var result = 0u;
    var remaining = input;
    var index = 0u;
    loop {
        if (remaining == 0u) {
            break;
        }
        let leading = countLeadingZeros(remaining);
        result ^= sobol_direction(index + leading);
        index += leading + 1u;
        remaining <<= leading;
        remaining <<= 1u;
    }
    return result;
}

fn sobol_burley(reversed_index: u32, dimension: u32, seed: u32) -> f32 {
    var result = 0u;
    if (dimension == 0u) {
        result = reverseBits(reversed_index);
    } else {
        result = sobol_dimension1(reversed_index);
    }
    let scrambled = reverseBits(reversed_bit_owen(result, seed));
    return f32(scrambled) * (1.0 / 4294967808.0);
}

fn sobol_pixel(pixel: vec2<i32>, stream: u32) -> vec2<f32> {
    let hashed = pcg2d(vec2<u32>(u32(pixel.x), u32(pixel.y)));
    var seed = hashed.x ^ hp_mix(hashed.y);
    seed ^= hp_mix(stream);
    let reversed_index = reversed_bit_owen(reverseBits(frame.tag.y), seed ^ 0xf8ade99au);
    return vec2<f32>(
        sobol_burley(reversed_index, 0u, seed ^ 0xe0aaaf76u),
        sobol_burley(reversed_index, 1u, seed ^ 0x94964d4eu),
    );
}

fn jitter_frame(ndc: vec2<f32>) -> vec2<f32> {
    return ndc - (frame.jitter.xy - 0.5) * 2.0 / frame.viewport.zw;
}

fn jittered(pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    let stream = u32(frame.jitter.w + 0.5);
    let offset = sobol_pixel(pixel, stream);
    return ndc - (offset - 0.5) * 2.0 / frame.viewport.zw;
}
