struct Params {
    view_dims: vec4<u32>,
    shared_dims: vec4<u32>,
    kernel_dims: vec4<u32>,
    padded: vec4<u32>,
    origin: vec4<f32>,
    shared_step: vec4<f32>,
    view_step: vec4<f32>,
    forward0: vec4<f32>,
    forward1: vec4<f32>,
    forward2: vec4<f32>,
    inverse0: vec4<f32>,
    inverse1: vec4<f32>,
    inverse2: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> taps: array<f32>;
@group(0) @binding(2) var<storage, read> measured: array<f32>;
@group(0) @binding(3) var<storage, read_write> projected: array<f32>;
@group(0) @binding(4) var<storage, read_write> blurred: array<f32>;
@group(0) @binding(5) var<storage, read_write> corrected: array<f32>;
@group(0) @binding(6) var<storage, read_write> padded_values: array<f32>;
@group(0) @binding(7) var<storage, read_write> estimate: array<f32>;
@group(0) @binding(8) var<storage, read_write> numerator: array<f32>;
@group(0) @binding(9) var<storage, read_write> denominator: array<f32>;

const FLOOR: f32 = 1.0e-6;
const BLOCK: u32 = 4u;

fn view_cell(x: u32, y: u32, z: u32) -> u32 {
    return x + params.view_dims.x * (y + params.view_dims.y * z);
}

fn shared_cell(x: u32, y: u32, z: u32) -> u32 {
    return x + params.shared_dims.x * (y + params.shared_dims.y * z);
}

fn padded_cell(x: u32, y: u32, z: u32) -> u32 {
    return x + params.padded.w * (y + params.padded.y * z);
}

fn mirrored(value: i32, limit: u32) -> u32 {
    if (limit <= 1u) {
        return 0u;
    }
    let span = i32(limit);
    var reflected = value;
    if (reflected < 0) {
        reflected = -reflected;
    } else if (reflected >= span) {
        reflected = 2 * (span - 1) - reflected;
    }
    return u32(clamp(reflected, 0, span - 1));
}

fn base_fraction(point: f32, extent: u32) -> vec2<f32> {
    let room = f32(max(i32(extent) - 2i, 0i));
    let held = clamp(floor(point), 0.0, room);
    return vec2<f32>(held, clamp(point - held, 0.0, 1.0));
}

fn gather_estimate(dims: vec3<u32>, point: vec3<f32>) -> f32 {
    if (point.x < 0.0 || point.y < 0.0 || point.z < 0.0) {
        return 0.0;
    }
    if (point.x > f32(dims.x - 1u) || point.y > f32(dims.y - 1u) || point.z > f32(dims.z - 1u)) {
        return 0.0;
    }
    let bx = base_fraction(point.x, dims.x);
    let by = base_fraction(point.y, dims.y);
    let bz = base_fraction(point.z, dims.z);
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let high_x = (corner & 1u) == 1u;
        let high_y = (corner & 2u) == 2u;
        let high_z = (corner & 4u) == 4u;
        var weight = 1.0;
        weight *= select(1.0 - bx.y, bx.y, high_x);
        weight *= select(1.0 - by.y, by.y, high_y);
        weight *= select(1.0 - bz.y, bz.y, high_z);
        let ix = min(u32(bx.x) + u32(high_x), dims.x - 1u);
        let iy = min(u32(by.x) + u32(high_y), dims.y - 1u);
        let iz = min(u32(bz.x) + u32(high_z), dims.z - 1u);
        total += weight * estimate[ix + dims.x * (iy + dims.y * iz)];
    }
    return total;
}

fn gather_corrected(dims: vec3<u32>, point: vec3<f32>) -> f32 {
    if (point.x < 0.0 || point.y < 0.0 || point.z < 0.0) {
        return 0.0;
    }
    if (point.x > f32(dims.x - 1u) || point.y > f32(dims.y - 1u) || point.z > f32(dims.z - 1u)) {
        return 0.0;
    }
    let bx = base_fraction(point.x, dims.x);
    let by = base_fraction(point.y, dims.y);
    let bz = base_fraction(point.z, dims.z);
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let high_x = (corner & 1u) == 1u;
        let high_y = (corner & 2u) == 2u;
        let high_z = (corner & 4u) == 4u;
        var weight = 1.0;
        weight *= select(1.0 - bx.y, bx.y, high_x);
        weight *= select(1.0 - by.y, by.y, high_y);
        weight *= select(1.0 - bz.y, bz.y, high_z);
        let ix = min(u32(bx.x) + u32(high_x), dims.x - 1u);
        let iy = min(u32(by.x) + u32(high_y), dims.y - 1u);
        let iz = min(u32(bz.x) + u32(high_z), dims.z - 1u);
        total += weight * corrected[ix + dims.x * (iy + dims.y * iz)];
    }
    return total;
}

fn gather_ones(dims: vec3<u32>, point: vec3<f32>) -> f32 {
    if (point.x < 0.0 || point.y < 0.0 || point.z < 0.0) {
        return 0.0;
    }
    if (point.x > f32(dims.x - 1u) || point.y > f32(dims.y - 1u) || point.z > f32(dims.z - 1u)) {
        return 0.0;
    }
    let bx = base_fraction(point.x, dims.x);
    let by = base_fraction(point.y, dims.y);
    let bz = base_fraction(point.z, dims.z);
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        var weight = 1.0;
        weight *= select(1.0 - bx.y, bx.y, (corner & 1u) == 1u);
        weight *= select(1.0 - by.y, by.y, (corner & 2u) == 2u);
        weight *= select(1.0 - bz.y, bz.y, (corner & 4u) == 4u);
        total += weight;
    }
    return total;
}

fn apply_forward(point: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(params.forward0.xyz, point) + params.forward0.w,
        dot(params.forward1.xyz, point) + params.forward1.w,
        dot(params.forward2.xyz, point) + params.forward2.w,
    );
}

fn apply_inverse(point: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(params.inverse0.xyz, point) + params.inverse0.w,
        dot(params.inverse1.xyz, point) + params.inverse1.w,
        dot(params.inverse2.xyz, point) + params.inverse2.w,
    );
}

fn centre() -> vec3<i32> {
    return vec3<i32>(
        i32(params.kernel_dims.x / 2u),
        i32(params.kernel_dims.y / 2u),
        i32(params.kernel_dims.z / 2u),
    );
}

@compute @workgroup_size(8, 8, 4)
fn resample_to_view(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.view_dims.xyz)) {
        return;
    }
    let world = (vec3<f32>(id) + 0.5) * params.view_step.xyz;
    let placed = apply_inverse(world);
    let point = (placed - params.origin.xyz) / params.shared_step.xyz - 0.5;
    projected[view_cell(id.x, id.y, id.z)] = gather_estimate(params.shared_dims.xyz, point);
}

@compute @workgroup_size(8, 8, 4)
fn resample_back(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.shared_dims.xyz)) {
        return;
    }
    let world = params.origin.xyz + (vec3<f32>(id) + 0.5) * params.shared_step.xyz;
    let placed = apply_forward(world);
    let point = placed / params.view_step.xyz - 0.5;
    numerator[shared_cell(id.x, id.y, id.z)] += gather_corrected(params.view_dims.xyz, point);
}

@compute @workgroup_size(8, 8, 4)
fn resample_cover(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.shared_dims.xyz)) {
        return;
    }
    let world = params.origin.xyz + (vec3<f32>(id) + 0.5) * params.shared_step.xyz;
    let placed = apply_forward(world);
    let point = placed / params.view_step.xyz - 0.5;
    denominator[shared_cell(id.x, id.y, id.z)] += gather_ones(params.view_dims.xyz, point);
}

@compute @workgroup_size(8, 8, 4)
fn zero_numerator(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.shared_dims.xyz)) {
        return;
    }
    numerator[shared_cell(id.x, id.y, id.z)] = 0.0;
}

@compute @workgroup_size(8, 8, 4)
fn update(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.shared_dims.xyz)) {
        return;
    }
    let index = shared_cell(id.x, id.y, id.z);
    let cover = denominator[index];
    if (cover > 0.0) {
        let value = estimate[index];
        estimate[index] = value * (numerator[index] / (cover + params.origin.w * value));
    }
}

@compute @workgroup_size(8, 8, 4)
fn pad_projected(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.padded.xyz)) {
        return;
    }
    let at = vec3<i32>(id) - centre();
    let source = vec3<u32>(
        mirrored(at.x, params.view_dims.x),
        mirrored(at.y, params.view_dims.y),
        mirrored(at.z, params.view_dims.z),
    );
    padded_values[padded_cell(id.x, id.y, id.z)] = projected[view_cell(source.x, source.y, source.z)];
}

@compute @workgroup_size(8, 8, 4)
fn pad_ratio(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id >= params.padded.xyz)) {
        return;
    }
    let at = vec3<i32>(id) - centre();
    let source = vec3<u32>(
        mirrored(at.x, params.view_dims.x),
        mirrored(at.y, params.view_dims.y),
        mirrored(at.z, params.view_dims.z),
    );
    let index = view_cell(source.x, source.y, source.z);
    padded_values[padded_cell(id.x, id.y, id.z)] = measured[index] / max(blurred[index], FLOOR);
}

@compute @workgroup_size(8, 8, 4)
fn blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let x0 = id.x * BLOCK;
    if (x0 >= params.view_dims.x || id.y >= params.view_dims.y || id.z >= params.view_dims.z) {
        return;
    }
    var a0 = 0.0;
    var a1 = 0.0;
    var a2 = 0.0;
    var a3 = 0.0;
    for (var tz = 0u; tz < params.kernel_dims.z; tz += 1u) {
        for (var ty = 0u; ty < params.kernel_dims.y; ty += 1u) {
            let row = padded_cell(x0, id.y + ty, id.z + tz);
            let weights = params.kernel_dims.x * (ty + params.kernel_dims.y * tz);
            var c0 = padded_values[row];
            var c1 = padded_values[row + 1u];
            var c2 = padded_values[row + 2u];
            for (var tx = 0u; tx < params.kernel_dims.x; tx += 1u) {
                let sample = padded_values[row + tx + 3u];
                let weight = taps[weights + tx];
                a0 += c0 * weight;
                a1 += c1 * weight;
                a2 += c2 * weight;
                a3 += sample * weight;
                c0 = c1;
                c1 = c2;
                c2 = sample;
            }
        }
    }
    let index = view_cell(x0, id.y, id.z);
    blurred[index] = a0;
    if (x0 + 1u < params.view_dims.x) {
        blurred[index + 1u] = a1;
    }
    if (x0 + 2u < params.view_dims.x) {
        blurred[index + 2u] = a2;
    }
    if (x0 + 3u < params.view_dims.x) {
        blurred[index + 3u] = a3;
    }
}

@compute @workgroup_size(8, 8, 4)
fn correct(@builtin(global_invocation_id) id: vec3<u32>) {
    let x0 = id.x * BLOCK;
    if (x0 >= params.view_dims.x || id.y >= params.view_dims.y || id.z >= params.view_dims.z) {
        return;
    }
    var a0 = 0.0;
    var a1 = 0.0;
    var a2 = 0.0;
    var a3 = 0.0;
    for (var tz = 0u; tz < params.kernel_dims.z; tz += 1u) {
        let flipped_z = params.kernel_dims.z - 1u - tz;
        for (var ty = 0u; ty < params.kernel_dims.y; ty += 1u) {
            let row = padded_cell(x0, id.y + ty, id.z + tz);
            let weights = params.kernel_dims.x * (params.kernel_dims.y - 1u - ty + params.kernel_dims.y * flipped_z);
            var c0 = padded_values[row];
            var c1 = padded_values[row + 1u];
            var c2 = padded_values[row + 2u];
            for (var tx = 0u; tx < params.kernel_dims.x; tx += 1u) {
                let sample = padded_values[row + tx + 3u];
                let weight = taps[weights + params.kernel_dims.x - 1u - tx];
                a0 += c0 * weight;
                a1 += c1 * weight;
                a2 += c2 * weight;
                a3 += sample * weight;
                c0 = c1;
                c1 = c2;
                c2 = sample;
            }
        }
    }
    let index = view_cell(x0, id.y, id.z);
    corrected[index] = a0;
    if (x0 + 1u < params.view_dims.x) {
        corrected[index + 1u] = a1;
    }
    if (x0 + 2u < params.view_dims.x) {
        corrected[index + 2u] = a2;
    }
    if (x0 + 3u < params.view_dims.x) {
        corrected[index + 3u] = a3;
    }
}
