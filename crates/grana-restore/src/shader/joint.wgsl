struct Params {
    view_dims: vec4<u32>,
    shared_dims: vec4<u32>,
    kernel_dims: vec4<u32>,
    origin: vec4<f32>,
    shared_step: vec4<f32>,
    view_step: vec4<f32>,
    forward0: vec4<f32>,
    forward1: vec4<f32>,
    forward2: vec4<f32>,
    inverse0: vec4<f32>,
    inverse1: vec4<f32>,
    inverse2: vec4<f32>,
    s_dims: vec4<u32>,
    s_origin: vec4<u32>,
    core_dims: vec4<u32>,
    core_origin: vec4<u32>,
    r_dims: vec4<u32>,
    r_origin: vec4<u32>,
    q_dims: vec4<u32>,
    q_origin: vec4<u32>,
    p_dims: vec4<u32>,
    p_origin: vec4<u32>,
    kernel_bank: vec4<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> estimate_tile: array<f32>;
@group(0) @binding(2) var<storage, read_write> measured_tile: array<f32>;
@group(0) @binding(3) var<storage, read_write> projected: array<f32>;
@group(0) @binding(4) var<storage, read_write> blurred: array<f32>;
@group(0) @binding(5) var<storage, read_write> corrected: array<f32>;
@group(0) @binding(6) var<storage, read_write> numerator: array<f32>;
@group(0) @binding(7) var<storage, read_write> denominator: array<f32>;
@group(0) @binding(8) var<storage, read> taps: array<f32>;

const FLOOR: f32 = 1.0e-6;

fn local_cell(x: u32, y: u32, z: u32, dims: vec3<u32>) -> u32 {
    return x + dims.x * (y + dims.y * z);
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

fn gather_estimate(point: vec3<f32>) -> f32 {
    let dims = params.shared_dims.xyz;
    if (point.x < 0.0 || point.y < 0.0 || point.z < 0.0) {
        return 0.0;
    }
    if (point.x > f32(dims.x - 1u) || point.y > f32(dims.y - 1u) || point.z > f32(dims.z - 1u)) {
        return 0.0;
    }
    let bx = base_fraction(point.x, dims.x);
    let by = base_fraction(point.y, dims.y);
    let bz = base_fraction(point.z, dims.z);
    let local_dims = params.s_dims.xyz;
    let base = params.s_origin.xyz;
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let high_x = (corner & 1u) == 1u;
        let high_y = (corner & 2u) == 2u;
        let high_z = (corner & 4u) == 4u;
        var weight = 1.0;
        weight *= select(1.0 - bx.y, bx.y, high_x);
        weight *= select(1.0 - by.y, by.y, high_y);
        weight *= select(1.0 - bz.y, bz.y, high_z);
        let ix = min(u32(bx.x) + u32(high_x), dims.x - 1u) - base.x;
        let iy = min(u32(by.x) + u32(high_y), dims.y - 1u) - base.y;
        let iz = min(u32(bz.x) + u32(high_z), dims.z - 1u) - base.z;
        total += weight * estimate_tile[local_cell(ix, iy, iz, local_dims)];
    }
    return total;
}

fn gather_corrected(point: vec3<f32>) -> f32 {
    let dims = params.view_dims.xyz;
    if (point.x < 0.0 || point.y < 0.0 || point.z < 0.0) {
        return 0.0;
    }
    if (point.x > f32(dims.x - 1u) || point.y > f32(dims.y - 1u) || point.z > f32(dims.z - 1u)) {
        return 0.0;
    }
    let bx = base_fraction(point.x, dims.x);
    let by = base_fraction(point.y, dims.y);
    let bz = base_fraction(point.z, dims.z);
    let local_dims = params.p_dims.xyz;
    let base = params.p_origin.xyz;
    var total = 0.0;
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let high_x = (corner & 1u) == 1u;
        let high_y = (corner & 2u) == 2u;
        let high_z = (corner & 4u) == 4u;
        var weight = 1.0;
        weight *= select(1.0 - bx.y, bx.y, high_x);
        weight *= select(1.0 - by.y, by.y, high_y);
        weight *= select(1.0 - bz.y, bz.y, high_z);
        let ix = min(u32(bx.x) + u32(high_x), dims.x - 1u) - base.x;
        let iy = min(u32(by.x) + u32(high_y), dims.y - 1u) - base.y;
        let iz = min(u32(bz.x) + u32(high_z), dims.z - 1u) - base.z;
        total += weight * corrected[local_cell(ix, iy, iz, local_dims)];
    }
    return total;
}

fn gather_cover(point: vec3<f32>) -> f32 {
    let dims = params.view_dims.xyz;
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

@compute @workgroup_size(8, 8, 4)
fn project(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.r_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let index = id + params.r_origin.xyz;
    let world = (vec3<f32>(index) + vec3<f32>(0.5)) * params.view_step.xyz;
    let placed = apply_inverse(world);
    let point = (placed - params.origin.xyz) / params.shared_step.xyz - vec3<f32>(0.5);
    projected[local_cell(id.x, id.y, id.z, dims)] = gather_estimate(point);
}

@compute @workgroup_size(8, 8, 4)
fn blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.q_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let q = id + params.q_origin.xyz;
    let c = centre();
    let view_dims = params.view_dims.xyz;
    let r_dims = params.r_dims.xyz;
    let r_origin = params.r_origin.xyz;
    var total = 0.0;
    for (var tz = 0u; tz < params.kernel_dims.z; tz += 1u) {
        let source_z = mirrored(i32(q.z) + i32(tz) - c.z, view_dims.z);
        let layer = min(source_z / max(params.kernel_bank.y, 1u), params.kernel_bank.x - 1u);
        let layer_base = layer * params.kernel_bank.z;
        for (var ty = 0u; ty < params.kernel_dims.y; ty += 1u) {
            let weights = layer_base + params.kernel_dims.x * (ty + params.kernel_dims.y * tz);
            for (var tx = 0u; tx < params.kernel_dims.x; tx += 1u) {
                let at = vec3<i32>(q) + vec3<i32>(i32(tx), i32(ty), i32(tz)) - c;
                let source = vec3<u32>(
                    mirrored(at.x, view_dims.x),
                    mirrored(at.y, view_dims.y),
                    source_z,
                ) - r_origin;
                total += taps[weights + tx] * projected[local_cell(source.x, source.y, source.z, r_dims)];
            }
        }
    }
    blurred[local_cell(id.x, id.y, id.z, dims)] = total;
}

@compute @workgroup_size(8, 8, 4)
fn ratio(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.q_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let index = local_cell(id.x, id.y, id.z, dims);
    measured_tile[index] = measured_tile[index] / max(blurred[index], FLOOR);
}

@compute @workgroup_size(8, 8, 4)
fn correct(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.p_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let p = id + params.p_origin.xyz;
    let c = centre();
    let view_dims = params.view_dims.xyz;
    let q_dims = params.q_dims.xyz;
    let q_origin = params.q_origin.xyz;
    var total = 0.0;
    for (var tz = 0u; tz < params.kernel_dims.z; tz += 1u) {
        let source_z = mirrored(i32(p.z) + i32(tz) - c.z, view_dims.z);
        let layer = min(source_z / max(params.kernel_bank.y, 1u), params.kernel_bank.x - 1u);
        let layer_base = layer * params.kernel_bank.z;
        let flipped_z = params.kernel_dims.z - 1u - tz;
        for (var ty = 0u; ty < params.kernel_dims.y; ty += 1u) {
            let weights = layer_base + params.kernel_dims.x * (params.kernel_dims.y - 1u - ty + params.kernel_dims.y * flipped_z);
            for (var tx = 0u; tx < params.kernel_dims.x; tx += 1u) {
                let at = vec3<i32>(p) + vec3<i32>(i32(tx), i32(ty), i32(tz)) - c;
                let source = vec3<u32>(
                    mirrored(at.x, view_dims.x),
                    mirrored(at.y, view_dims.y),
                    source_z,
                ) - q_origin;
                let weight = taps[weights + params.kernel_dims.x - 1u - tx];
                total += weight * measured_tile[local_cell(source.x, source.y, source.z, q_dims)];
            }
        }
    }
    corrected[local_cell(id.x, id.y, id.z, dims)] = total;
}

@compute @workgroup_size(8, 8, 4)
fn accumulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.core_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let cell = id + params.core_origin.xyz;
    let world = params.origin.xyz + (vec3<f32>(cell) + vec3<f32>(0.5)) * params.shared_step.xyz;
    let placed = apply_forward(world);
    let point = placed / params.view_step.xyz - vec3<f32>(0.5);
    let index = local_cell(id.x, id.y, id.z, dims);
    numerator[index] += gather_corrected(point);
}

@compute @workgroup_size(8, 8, 4)
fn cover(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.core_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let cell = id + params.core_origin.xyz;
    let world = params.origin.xyz + (vec3<f32>(cell) + vec3<f32>(0.5)) * params.shared_step.xyz;
    let placed = apply_forward(world);
    let point = placed / params.view_step.xyz - vec3<f32>(0.5);
    let index = local_cell(id.x, id.y, id.z, dims);
    denominator[index] += gather_cover(point);
}

@compute @workgroup_size(8, 8, 4)
fn update(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = params.core_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let cell = id + params.core_origin.xyz;
    let local = cell - params.s_origin.xyz;
    let core = local_cell(id.x, id.y, id.z, dims);
    let s_dims = params.s_dims.xyz;
    let old = estimate_tile[local_cell(local.x, local.y, local.z, s_dims)];
    let count = denominator[core];
    if (count > 0.0) {
        numerator[core] = old * (numerator[core] / (count + params.origin.w * old));
    } else {
        numerator[core] = old;
    }
}
