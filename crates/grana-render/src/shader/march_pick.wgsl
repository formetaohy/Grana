@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc, frame.lens);
    reset_lanes();
    var state = MarchState(0.0, 0.0, 0.0, 0u, 0u, 0u, 0u, 0u);
    let march = march_volume(pixel, resolution, 0.0, &state);
    if (march.row == NO_ROW) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL, march.row + 1u), march.depth);
}
