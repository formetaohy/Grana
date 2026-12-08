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

fn jitter_frame(ndc: vec2<f32>) -> vec2<f32> {
    return ndc - (frame.jitter.xy - 0.5) * 2.0 / frame.viewport.zw;
}

fn jittered(pixel: vec2<i32>, ndc: vec2<f32>) -> vec2<f32> {
    let stream = u32(frame.jitter.w + 0.5);
    let hashed = pcg2d(vec2<u32>(u32(pixel.x), u32(pixel.y)) + vec2<u32>(stream * 39916801u, 0u));
    let rotation = vec2<f32>(hashed) * (1.0 / 4294967296.0);
    let rotated = fract(frame.jitter.xy + rotation) - 0.5;
    return ndc - rotated * 2.0 / frame.viewport.zw;
}
