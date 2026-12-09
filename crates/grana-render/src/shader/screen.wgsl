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

fn sobol_seed(pixel: vec2<i32>) -> u32 {
    let stream = u32(frame.jitter.w + 0.5);
    let hashed = pcg2d(vec2<u32>(u32(pixel.x), u32(pixel.y)));
    var seed = hashed.x ^ hp_mix(hashed.y);
    return seed ^ hp_mix(stream);
}

fn sobol_phase(pixel: vec2<i32>) -> f32 {
    let seed = sobol_seed(pixel);
    let reversed_index = reversed_bit_owen(reverseBits(frame.tag.y), seed ^ 0xf8ade99au);
    return sobol_burley(reversed_index, 1u, seed ^ 0x8f3b7c1du);
}

fn jittered(pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    let stream = u32(frame.jitter.w + 0.5);
    let offset = sobol_pixel(pixel, stream);
    return ndc - (offset - 0.5) * 2.0 / frame.viewport.zw;
}
