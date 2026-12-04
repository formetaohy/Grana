@group(4) @binding(0) var<storage, read_write> oit_keys: array<atomic<u32>>;
@group(4) @binding(1) var<storage, read_write> oit_colors: array<vec2<u32>>;

const OIT_ALPHA_FLOOR: f32 = 1.0e-3;

fn oit_index(origin: vec2<i32>, size: vec2<i32>, pixel: vec2<i32>) -> i32 {
    let local = pixel - origin;
    if (local.x < 0 || local.y < 0 || local.x >= size.x || local.y >= size.y) {
        return -1;
    }
    return local.y * size.x + local.x;
}

fn oit_insert(index: u32, layers: u32, depth: f32) {
    let base = index * layers;
    var carry = oit_key(depth);
    for (var layer = 0u; layer < layers; layer += 1u) {
        if (carry == 0u) {
            break;
        }
        let stored = atomicMax(&oit_keys[base + layer], carry);
        if (stored == carry) {
            break;
        }
        if (stored < carry) {
            carry = stored;
        }
    }
}

fn oit_rank(index: u32, layers: u32, depth: f32) -> u32 {
    let base = index * layers;
    let key = oit_key(depth);
    var rank = 0u;
    for (var layer = 0u; layer < layers; layer += 1u) {
        if (atomicLoad(&oit_keys[base + layer]) > key) {
            rank += 1u;
        }
    }
    return rank;
}

fn oit_store(index: u32, layers: u32, depth: f32, premultiplied: vec4<f32>) -> bool {
    let base = index * layers;
    let rank = oit_rank(index, layers, depth);
    if (rank >= layers) {
        return false;
    }
    if (atomicLoad(&oit_keys[base + rank]) != oit_key(depth)) {
        return false;
    }
    oit_colors[base + rank] = vec2<u32>(
        pack2x16float(premultiplied.rg),
        pack2x16float(premultiplied.ba),
    );
    return true;
}

struct Residual {
    @location(0) color: vec4<f32>,
    @location(1) moment: vec4<f32>,
}

fn oit_residual(alpha: f32, color: vec3<f32>, depth: f32) -> Residual {
    var output: Residual;
    output.color = vec4<f32>(0.0);
    output.moment = vec4<f32>(0.0);
    if (alpha <= OIT_ALPHA_FLOOR) {
        return output;
    }
    let tau = -log(max(1.0 - alpha, OIT_ALPHA_FLOOR));
    output.color = vec4<f32>(color * tau, tau);
    output.moment = vec4<f32>(clamp(depth, 0.0, 1.0) * tau, 0.0, 0.0, 0.0);
    return output;
}
