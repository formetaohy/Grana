const PEAK_UNSET: u32 = 0u;

const PEAK_MAXIMUM: u32 = 0x7f7ffffeu;

fn peak_encode(value: f32) -> u32 {
    return min(bitcast<u32>(max(value, 0.0)), PEAK_MAXIMUM) + 1u;
}

fn peak_decode(bits: u32) -> f32 {
    if (bits == PEAK_UNSET) {
        return -1.0;
    }
    return bitcast<f32>(bits - 1u);
}
