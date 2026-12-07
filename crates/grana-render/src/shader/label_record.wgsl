const LABEL_NEAR_SCALE: f32 = 1.0e7;
const LABEL_NEAR_NONE: u32 = 0u;
const LABEL_ISOVALUE: f32 = 0.5;

struct LabelRecord {
    near: atomic<u32>,
    rg: u32,
    ba: u32,
}

struct LabelHeld {
    near: u32,
    rg: u32,
    ba: u32,
}

fn label_near_encode(depth: f32) -> u32 {
    return u32((1.0 - clamp(depth, 0.0, 1.0)) * LABEL_NEAR_SCALE) + 1u;
}

fn label_near_decode(bits: u32) -> f32 {
    if (bits == LABEL_NEAR_NONE) {
        return 1.0;
    }
    return 1.0 - f32(bits - 1u) / LABEL_NEAR_SCALE;
}

fn label_pack(colour: vec4<f32>) -> vec2<u32> {
    return vec2<u32>(pack2x16float(colour.rg), pack2x16float(colour.ba));
}

fn label_unpack(rg: u32, ba: u32) -> vec4<f32> {
    let low = unpack2x16float(rg);
    let high = unpack2x16float(ba);
    return vec4<f32>(low.x, low.y, high.x, high.y);
}
