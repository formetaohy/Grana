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

fn sample_seed(pixel: vec2<i32>) -> u32 {
    let stream = u32(frame.jitter.w + 0.5);
    let hashed = pcg2d(vec2<u32>(u32(pixel.x), u32(pixel.y)));
    return hashed.x ^ hp_mix(hashed.y) ^ hp_mix(stream);
}

fn sample_pixel_at(index: u32, pixel: vec2<i32>) -> vec2<f32> {
    let seed = sample_seed(pixel);
    let shuffled = sample_shuffled_at(index, seed);
    return vec2<f32>(
        sz_sample(shuffled, 0u, seed ^ 0xe0aaaf76u),
        sz_sample(shuffled, 1u, seed ^ 0x94964d4eu),
    );
}

fn sample_pixel(pixel: vec2<i32>) -> vec2<f32> {
    return sample_pixel_at(frame.tag.y, pixel);
}

fn jitter_frame(ndc: vec2<f32>) -> vec2<f32> {
    return ndc - (frame.jitter.xy - 0.5) * 2.0 / frame.viewport.zw;
}

fn sample_phase_at(index: u32, pixel: vec2<i32>) -> f32 {
    let seed = sample_seed(pixel);
    let shuffled = sample_shuffled_at(index, seed);
    let base = sz_sample(shuffled, 2u, seed ^ 0x8f3b7c1du);
    let roll = sz_sample(shuffled, 4u, seed ^ 0x27d4eb2fu);
    let lattice = (f32(index) + 0.5) / (f32(index) + 1.0);
    let offset = roll / (f32(index) + 1.0);
    let folded = select(lattice + offset, lattice + offset - 1.0, lattice + offset >= 1.0);
    return fract(base + folded);
}

fn sample_phase(pixel: vec2<i32>) -> f32 {
    return sample_phase_at(frame.tag.y, pixel);
}

fn jittered_at(index: u32, pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    let offset = sample_pixel_at(index, pixel);
    return ndc - (offset - 0.5) * 2.0 / frame.viewport.zw;
}

fn jittered(pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    return jittered_at(frame.tag.y, pixel, ndc);
}
