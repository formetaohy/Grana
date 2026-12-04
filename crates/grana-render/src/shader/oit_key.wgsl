fn oit_key(depth: f32) -> u32 {
    return ~bitcast<u32>(clamp(depth, 0.0, 1.0));
}

fn oit_key_depth(key: u32) -> f32 {
    return bitcast<f32>(~key);
}
