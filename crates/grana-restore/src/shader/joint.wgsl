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
    dispatch_origin: vec4<u32>,
    dispatch_dims: vec4<u32>,
    pad_dims: vec4<u32>,
}

struct Tap {
    offset: i32,
    weight: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> estimate_tile: array<f32>;
@group(0) @binding(2) var<storage, read> measured_tile: array<f32>;
@group(0) @binding(3) var<storage, read_write> projected: array<f32>;
@group(0) @binding(4) var<storage, read_write> ratio_values: array<f32>;
@group(0) @binding(5) var<storage, read_write> corrected: array<f32>;
@group(0) @binding(6) var<storage, read_write> normalization: array<f32>;
@group(0) @binding(7) var<storage, read_write> numerator: array<f32>;
@group(0) @binding(8) var<storage, read_write> denominator: array<f32>;
@group(0) @binding(9) var<storage, read> taps: array<f32>;
@group(0) @binding(10) var<storage, read> blur_taps: array<Tap>;
@group(0) @binding(11) var<storage, read> corr_taps: array<Tap>;
@group(0) @binding(12) var<storage, read_write> proj_pad: array<f32>;

const FLOOR: f32 = 1.0e-20;
const INF: f32 = 3.0e38;

fn local_cell(x: u32, y: u32, z: u32, dims: vec3<u32>) -> u32 {
    return x + dims.x * (y + dims.y * z);
}

fn in_box(p: vec3<i32>, lo: vec3<i32>, hi: vec3<i32>) -> bool {
    return all(p >= lo) && all(p < hi);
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

fn view_to_shared_index(v: vec3<f32>) -> vec3<f32> {
    let view_point = (v + vec3<f32>(0.5)) * params.view_step.xyz;
    let world = apply_inverse(view_point);
    return (world - params.origin.xyz) / params.shared_step.xyz - vec3<f32>(0.5);
}

fn shared_index_to_view(s: vec3<f32>) -> vec3<f32> {
    let world = params.origin.xyz + (s + vec3<f32>(0.5)) * params.shared_step.xyz;
    let placed = apply_forward(world);
    return placed / params.view_step.xyz - vec3<f32>(0.5);
}

fn tent(pos: vec3<f32>, cell: vec3<f32>) -> f32 {
    let d = abs(pos - cell);
    return max(0.0, 1.0 - d.x) * max(0.0, 1.0 - d.y) * max(0.0, 1.0 - d.z);
}

fn layer_base(z: u32) -> u32 {
    let band = max(params.kernel_bank.y, 1u);
    let layers = max(params.kernel_bank.x, 1u);
    let layer = min(z / band, layers - 1u);
    return layer * params.kernel_bank.z;
}

fn reflect_index(v: i32, n: i32) -> i32 {
    if (n <= 1) {
        return 0;
    }
    let period = 2 * n;
    var r = v % period;
    if (r < 0) {
        r += period;
    }
    if (r >= n) {
        r = period - 1 - r;
    }
    return r;
}

fn reflect_axis(v: i32, n: i32, narrow: bool) -> i32 {
    if (narrow) {
        let a = select(v, -v - 1, v < 0);
        return select(a, 2 * n - 1 - a, a >= n);
    }
    return reflect_index(v, n);
}

fn floor_div(a: i32, b: i32) -> i32 {
    let q = a / b;
    if (a % b != 0 && ((a < 0) != (b < 0))) {
        return q - 1;
    }
    return q;
}

fn ceil_div(a: i32, b: i32) -> i32 {
    return -floor_div(-a, b);
}

fn origins_axis(s: i32, n: i32, k: i32, out: ptr<function, array<i32, 64>>) -> u32 {
    var count = 0u;
    let c = k / 2;
    let lo = -(k - 1 - c);
    let hi = n - 1 + c;
    let period = 2 * n;
    for (var family = 0; family < 2; family += 1) {
        let base = select(-s - 1, s, family == 0);
        let k0 = ceil_div(lo - base, period);
        let k1 = floor_div(hi - base, period);
        for (var step = k0; step <= k1; step += 1) {
            if (count < 64u) {
                out[count] = base + step * period;
                count += 1u;
            }
        }
    }
    return count;
}

@compute @workgroup_size(8, 8, 4)
fn project(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.r_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let v = vec3<i32>(id + params.r_origin.xyz);
    let pos = view_to_shared_index(vec3<f32>(v));
    let base = vec3<i32>(floor(pos));
    let slo = vec3<i32>(params.s_origin.xyz);
    let shi = slo + vec3<i32>(params.s_dims.xyz);
    let dlo = vec3<i32>(0);
    let dhi = vec3<i32>(params.shared_dims.xyz);
    var sum = 0.0;
    for (var oz = 0; oz < 2; oz += 1) {
        for (var oy = 0; oy < 2; oy += 1) {
            for (var ox = 0; ox < 2; ox += 1) {
                let cell = base + vec3<i32>(ox, oy, oz);
                if (!in_box(cell, dlo, dhi) || !in_box(cell, slo, shi)) {
                    continue;
                }
                let w = tent(pos, vec3<f32>(cell));
                let local = vec3<u32>(cell - slo);
                sum += w * estimate_tile[local_cell(local.x, local.y, local.z, params.s_dims.xyz)];
            }
        }
    }
    projected[local_cell(id.x, id.y, id.z, dims)] = sum;
}

@compute @workgroup_size(8, 8, 4)
fn pad_project(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.pad_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let c = vec3<i32>(params.kernel_dims.xyz / 2u);
    let view = vec3<i32>(params.view_dims.xyz);
    let q_origin = vec3<i32>(params.q_origin.xyz);
    let raw = vec3<i32>(id) + q_origin - c;
    let narrow = all(c < view);
    let s = vec3<i32>(
        reflect_axis(raw.x, view.x, narrow),
        reflect_axis(raw.y, view.y, narrow),
        reflect_axis(raw.z, view.z, narrow),
    );
    let rlo = vec3<i32>(params.r_origin.xyz);
    let rhi = rlo + vec3<i32>(params.r_dims.xyz);
    var value = 0.0;
    if (in_box(s, rlo, rhi)) {
        let local = vec3<u32>(s - rlo);
        value = projected[local_cell(local.x, local.y, local.z, params.r_dims.xyz)];
    }
    proj_pad[local_cell(id.x, id.y, id.z, dims)] = value;
}

@compute @workgroup_size(8, 8, 4)
fn blur_ratio(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.q_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let index = local_cell(id.x, id.y, id.z, dims);
    if (params.kernel_bank.x <= 1u) {
        let c = params.kernel_dims.xyz / 2u;
        let pad_dims = params.pad_dims.xyz;
        let base = i32(local_cell(id.x + c.x, id.y + c.y, id.z + c.z, pad_dims));
        let count = params.kernel_bank.w;
        var fast_blurred = 0.0;
        var i = 0u;
        for (; i + 4u <= count; i += 4u) {
            let t0 = blur_taps[i];
            let t1 = blur_taps[i + 1u];
            let t2 = blur_taps[i + 2u];
            let t3 = blur_taps[i + 3u];
            fast_blurred += t0.weight * proj_pad[u32(base - t0.offset)];
            fast_blurred += t1.weight * proj_pad[u32(base - t1.offset)];
            fast_blurred += t2.weight * proj_pad[u32(base - t2.offset)];
            fast_blurred += t3.weight * proj_pad[u32(base - t3.offset)];
        }
        for (; i < count; i += 1u) {
            let t = blur_taps[i];
            fast_blurred += t.weight * proj_pad[u32(base - t.offset)];
        }
        ratio_values[index] = measured_tile[index] / max(fast_blurred, FLOOR);
        return;
    }

    let kdims = params.kernel_dims.xyz;
    let c = vec3<i32>(kdims / 2u);
    let q = vec3<i32>(id + params.q_origin.xyz);
    let vlo = vec3<i32>(0);
    let vhi = vec3<i32>(params.view_dims.xyz);
    let rlo = vec3<i32>(params.r_origin.xyz);
    let rhi = rlo + vec3<i32>(params.r_dims.xyz);
    if (all(q - c >= rlo) && all(q + c < rhi) && all(q - c >= vlo) && all(q + c < vhi)) {
        var blurred = 0.0;
        for (var tz = 0u; tz < kdims.z; tz += 1u) {
            for (var ty = 0u; ty < kdims.y; ty += 1u) {
                for (var tx = 0u; tx < kdims.x; tx += 1u) {
                    let s = q - (vec3<i32>(i32(tx), i32(ty), i32(tz)) - c);
                    let tap = tx + kdims.x * (ty + kdims.y * tz);
                    let local = vec3<u32>(s - rlo);
                    blurred += taps[layer_base(u32(s.z)) + tap] * projected[local_cell(local.x, local.y, local.z, params.r_dims.xyz)];
                }
            }
        }
        ratio_values[index] = measured_tile[index] / max(blurred, FLOOR);
        return;
    }
    var blurred = 0.0;
    let narrow = all(c < vhi);
    let rdims = params.r_dims.xyz;
    for (var tz = 0u; tz < kdims.z; tz += 1u) {
        let sz = reflect_axis(q.z - (i32(tz) - c.z), vhi.z, narrow);
        if (sz < rlo.z || sz >= rhi.z) {
            continue;
        }
        let base_z = layer_base(u32(sz));
        let lz = u32(sz - rlo.z);
        for (var ty = 0u; ty < kdims.y; ty += 1u) {
            let sy = reflect_axis(q.y - (i32(ty) - c.y), vhi.y, narrow);
            if (sy < rlo.y || sy >= rhi.y) {
                continue;
            }
            let ly = u32(sy - rlo.y);
            let base_row = i32(local_cell(0u, ly, lz, rdims)) - rlo.x;
            let tap_row = base_z + kdims.x * (ty + kdims.y * tz);
            for (var tx = 0u; tx < kdims.x; tx += 1u) {
                let sx = reflect_axis(q.x - (i32(tx) - c.x), vhi.x, narrow);
                if (sx < rlo.x || sx >= rhi.x) {
                    continue;
                }
                blurred += taps[tap_row + tx] * projected[u32(base_row + sx)];
            }
        }
    }
    ratio_values[index] = measured_tile[index] / max(blurred, FLOOR);
}

@compute @workgroup_size(8, 8, 4)
fn correct(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.p_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let kdims = params.kernel_dims.xyz;
    let c = vec3<i32>(kdims / 2u);
    let s = vec3<i32>(id + params.p_origin.xyz);
    let base_layer = layer_base(u32(s.z));
    let vlo = vec3<i32>(0);
    let vhi = vec3<i32>(params.view_dims.xyz);
    let qlo = vec3<i32>(params.q_origin.xyz);
    let qhi = qlo + vec3<i32>(params.q_dims.xyz);
    let index = local_cell(id.x, id.y, id.z, dims);
    if (all(s - c >= qlo) && all(s + c < qhi) && all(s - c >= vlo) && all(s + c < vhi)) {
        if (params.kernel_bank.x <= 1u) {
            var fast_corr = 0.0;
            var fast_norm = 0.0;
            let ls = vec3<u32>(s - qlo);
            let base = i32(local_cell(ls.x, ls.y, ls.z, params.q_dims.xyz));
            let count = params.kernel_bank.w;
            var i = 0u;
            for (; i + 4u <= count; i += 4u) {
                let t0 = corr_taps[i];
                let t1 = corr_taps[i + 1u];
                let t2 = corr_taps[i + 2u];
                let t3 = corr_taps[i + 3u];
                fast_corr += t0.weight * ratio_values[u32(base + t0.offset)];
                fast_corr += t1.weight * ratio_values[u32(base + t1.offset)];
                fast_corr += t2.weight * ratio_values[u32(base + t2.offset)];
                fast_corr += t3.weight * ratio_values[u32(base + t3.offset)];
                fast_norm += t0.weight;
                fast_norm += t1.weight;
                fast_norm += t2.weight;
                fast_norm += t3.weight;
            }
            for (; i < count; i += 1u) {
                let t = corr_taps[i];
                fast_corr += t.weight * ratio_values[u32(base + t.offset)];
                fast_norm += t.weight;
            }
            corrected[index] = fast_corr;
            normalization[index] = fast_norm;
            return;
        }
        var corr = 0.0;
        var norm = 0.0;
        for (var tz = 0u; tz < kdims.z; tz += 1u) {
            for (var ty = 0u; ty < kdims.y; ty += 1u) {
                for (var tx = 0u; tx < kdims.x; tx += 1u) {
                    let q = s + (vec3<i32>(i32(tx), i32(ty), i32(tz)) - c);
                    let tap = tx + kdims.x * (ty + kdims.y * tz);
                    let weight = taps[base_layer + tap];
                    let local = vec3<u32>(q - qlo);
                    corr += weight * ratio_values[local_cell(local.x, local.y, local.z, params.q_dims.xyz)];
                    norm += weight;
                }
            }
        }
        corrected[index] = corr;
        normalization[index] = norm;
        return;
    }
    var corr = 0.0;
    var norm = 0.0;
    var xs: array<i32, 64>;
    var ys: array<i32, 64>;
    var zs: array<i32, 64>;
    let nx = origins_axis(s.x, vhi.x, i32(kdims.x), &xs);
    let ny = origins_axis(s.y, vhi.y, i32(kdims.y), &ys);
    let nz = origins_axis(s.z, vhi.z, i32(kdims.z), &zs);
    for (var iz = 0u; iz < nz; iz += 1u) {
        let mz = zs[iz];
        for (var iy = 0u; iy < ny; iy += 1u) {
            let my = ys[iy];
            for (var ix = 0u; ix < nx; ix += 1u) {
                let mx = xs[ix];
                for (var tz = 0u; tz < kdims.z; tz += 1u) {
                    let qz = mz + i32(tz) - c.z;
                    if (qz < vlo.z || qz >= vhi.z || qz < qlo.z || qz >= qhi.z) {
                        continue;
                    }
                    let lz = u32(qz - qlo.z);
                    for (var ty = 0u; ty < kdims.y; ty += 1u) {
                        let qy = my + i32(ty) - c.y;
                        if (qy < vlo.y || qy >= vhi.y || qy < qlo.y || qy >= qhi.y) {
                            continue;
                        }
                        let ly = u32(qy - qlo.y);
                        let lo_t = max(0, qlo.x - mx + c.x);
                        let hi_t = min(i32(kdims.x), min(vhi.x, qhi.x) - mx + c.x);
                        let tap_begin = base_layer + kdims.x * (ty + kdims.y * tz) + u32(lo_t);
                        let q_start = u32(mx + lo_t - c.x - qlo.x);
                        let ratio_start = local_cell(q_start, ly, lz, params.q_dims.xyz);
                        var tx = lo_t;
                        for (; tx < hi_t; tx += 1) {
                            let step = u32(tx - lo_t);
                            let weight = taps[tap_begin + step];
                            corr += weight * ratio_values[ratio_start + step];
                            norm += weight;
                        }
                    }
                }
            }
        }
    }
    corrected[index] = corr;
    normalization[index] = norm;
}

@compute @workgroup_size(8, 8, 4)
fn accumulate(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.core_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let cell = vec3<i32>(id + params.core_origin.xyz);
    let sc = vec3<f32>(cell);
    let lim = vec3<i32>(params.view_dims.xyz) - vec3<i32>(1);
    var lo = vec3<f32>(INF);
    var hi = vec3<f32>(-INF);
    for (var corner = 0u; corner < 8u; corner += 1u) {
        let d = vec3<f32>(
            select(-1.0, 1.0, (corner & 1u) != 0u),
            select(-1.0, 1.0, (corner & 2u) != 0u),
            select(-1.0, 1.0, (corner & 4u) != 0u),
        );
        let vp = shared_index_to_view(sc + d);
        lo = min(lo, vp);
        hi = max(hi, vp);
    }
    let vlo = max(vec3<i32>(floor(lo)) - vec3<i32>(1), vec3<i32>(0));
    let vhi = min(vec3<i32>(ceil(hi)) + vec3<i32>(1), lim);
    let plo = vec3<i32>(params.p_origin.xyz);
    let phi = plo + vec3<i32>(params.p_dims.xyz);
    var num = 0.0;
    var den = 0.0;
    for (var vz = vlo.z; vz <= vhi.z; vz += 1) {
        for (var vy = vlo.y; vy <= vhi.y; vy += 1) {
            for (var vx = vlo.x; vx <= vhi.x; vx += 1) {
                let v = vec3<i32>(vx, vy, vz);
                if (!in_box(v, plo, phi)) {
                    continue;
                }
                let pos = view_to_shared_index(vec3<f32>(v));
                let w = tent(pos, sc);
                if (w <= 0.0) {
                    continue;
                }
                let local = vec3<u32>(v - plo);
                let index = local_cell(local.x, local.y, local.z, params.p_dims.xyz);
                num += w * corrected[index];
                den += w * normalization[index];
            }
        }
    }
    let local_core = local_cell(id.x, id.y, id.z, dims);
    numerator[local_core] += num;
    denominator[local_core] += den;
}

@compute @workgroup_size(8, 8, 4)
fn update(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    let dims = params.core_dims.xyz;
    if (any(id >= dims)) {
        return;
    }
    let cell = id + params.core_origin.xyz;
    let lo = params.s_origin.xyz;
    let local = cell - lo;
    let old = estimate_tile[local_cell(local.x, local.y, local.z, params.s_dims.xyz)];
    let index = local_cell(id.x, id.y, id.z, dims);
    let raw_den = denominator[index];
    let den = raw_den + params.origin.w;
    numerator[index] = select(old, old * (numerator[index] / max(den, FLOOR)), raw_den > 1.0e-12);
}
