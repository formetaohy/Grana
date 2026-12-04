const SWEEP_WORDS: u32 = 16u;

fn sweep_word(pixel: vec2<i32>, sample: u32) -> u32 {
    return pixel_slot(pixel) * SWEEP_WORDS + sample / 2u;
}

fn sweep_opacity(pixel: vec2<i32>, sample: u32) -> f32 {
    let pair = unpack2x16float(sweep_state[sweep_word(pixel, sample)]);
    return select(pair.y, pair.x, sample % 2u == 0u);
}

fn sweep_store(pixel: vec2<i32>, sample: u32, opacity: f32) {
    let word = sweep_word(pixel, sample);
    let held = unpack2x16float(sweep_state[word]);
    sweep_state[word] = pack2x16float(
        select(vec2<f32>(held.x, opacity), vec2<f32>(opacity, held.y), sample % 2u == 0u),
    );
}

@fragment
fn fs_sweep(input: VertexOutput) -> VolumeOutput {
    let pixel = vec2<i32>(input.clip_position.xy);
    let total = max(frame.sweep.z, 1.0);
    let count = u32(frame.sweep.y);
    let shift = u32(frame.sweep.x);
    var peaks: array<f32, CHANNEL_LIMIT>;
    if (MIP) {
        for (var channel = 0u; channel < CHANNEL_LIMIT; channel += 1u) {
            peaks[channel] = -1.0;
        }
    }
    var radiance = vec3<f32>(0.0);
    var ambient = vec3<f32>(0.0);
    var opacity = 0.0;
    var surface = vec2<f32>(UNREACHED_DEPTH, UNREACHED_DEPTH);
    var normal = vec4<f32>(0.0);
    if (frame.sweep.w > 0.5) {
        let held = read_carry(pixel);
        radiance = held.radiance;
        ambient = held.ambient;
        opacity = 1.0 - held.transmittance;
        surface = held.surface;
        normal = held.normal;
    }
    for (var index = 0u; index < count; index += 1u) {
        let sample = shift + index;
        let ndc = input.ndc - frame.sweep_jitter[index].xy;
        let resolution = resolve(
            pixel,
            ndc,
            frame.sweep_jitter[index].z,
            frame.sweep_lens[index],
        );
        let held = sweep_opacity(pixel, sample);
        let prefix = March(
            vec3<f32>(0.0),
            vec3<f32>(0.0),
            1.0 - held,
            surface,
            normal,
            NO_ROW,
            false,
        );
        let march = march_volume(prefix, resolution, &peaks, false);
        let weight = select(1.0, SAMPLE_PRIOR, sample == 0u) / (total + SAMPLE_PRIOR - 1.0);
        radiance += march.radiance * weight;
        ambient += march.ambient * weight;
        let reached = 1.0 - march.transmittance;
        opacity += (reached - held) * weight;
        if (surface.x >= UNREACHED_DEPTH) {
            surface.x = march.surface.x;
        }
        if (surface.y >= 1.0) {
            surface.y = march.surface.y;
            normal = march.normal;
        }
        sweep_store(pixel, sample, reached);
    }
    if (MIP && projection() && peak_chained()) {
        store_peaks(pixel, peaks);
    }
    return VolumeOutput(
        vec4<f32>(radiance, opacity),
        surface,
        normal,
        vec4<f32>(ambient, 0.0),
    );
}
