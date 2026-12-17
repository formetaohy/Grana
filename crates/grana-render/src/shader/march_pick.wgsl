@fragment
fn fs_pick(input: VertexOutput) -> PickOutput {
    let pixel = scene_pixel(input.ndc);
    let resolution = resolve(pixel, input.ndc, frame.lens);
    reset_lanes();
    let march = march_volume(pixel, resolution, 0.0);
    if (march.row == NO_ROW) {
        discard;
    }
    return PickOutput(vec2<u32>(PICK_LABEL + march.channel, march.row), march.depth);
}
