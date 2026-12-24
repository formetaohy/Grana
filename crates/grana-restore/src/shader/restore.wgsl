struct Params {
    volume: vec4<u32>,
    kernel: vec4<u32>,
    bank: vec4<u32>,
    dispatch_origin: vec4<u32>,
    dispatch_dims: vec4<u32>,
}

struct Tap {
    offset: i32,
    weight: f32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> taps: array<f32>;
@group(0) @binding(2) var<storage, read> measured: array<f32>;
@group(0) @binding(3) var<storage, read> estimate: array<f32>;
@group(0) @binding(4) var<storage, read_write> updated: array<f32>;
@group(0) @binding(5) var<storage, read_write> ratio: array<f32>;
@group(0) @binding(6) var<storage, read> flat_taps: array<Tap>;

const FLOOR: f32 = 1.0e-20;

fn cell(x: u32, y: u32, z: u32) -> u32 {
    return x + params.volume.x * (y + params.volume.y * z);
}

fn layer_base(z_local: u32) -> u32 {
    let first = params.volume.w;
    let band = max(params.kernel.w, 1u);
    let layers = max(params.bank.x, 1u);
    let layer = min((first + z_local) / band, layers - 1u);
    return layer * params.bank.y;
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
fn ratio_pass(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    if (any(id >= params.volume.xyz)) {
        return;
    }
    let kdims = params.kernel.xyz;
    let c = vec3<i32>(kdims / 2u);
    let lim = vec3<i32>(params.volume.xyz);
    let q = vec3<i32>(id);
    let index = cell(id.x, id.y, id.z);
    if (params.bank.x == 1u && all(q >= c) && all(q + c < lim)) {
        var fast_sum = 0.0;
        let base = i32(index);
        let count = params.bank.z;
        var i = 0u;
        for (; i + 4u <= count; i += 4u) {
            let t0 = flat_taps[i];
            let t1 = flat_taps[i + 1u];
            let t2 = flat_taps[i + 2u];
            let t3 = flat_taps[i + 3u];
            fast_sum += t0.weight * estimate[u32(base - t0.offset)];
            fast_sum += t1.weight * estimate[u32(base - t1.offset)];
            fast_sum += t2.weight * estimate[u32(base - t2.offset)];
            fast_sum += t3.weight * estimate[u32(base - t3.offset)];
        }
        for (; i < count; i += 1u) {
            let t = flat_taps[i];
            fast_sum += t.weight * estimate[u32(base - t.offset)];
        }
        ratio[index] = measured[index] / max(fast_sum, FLOOR);
        return;
    }
    var sum = 0.0;
    if (all(q >= c) && all(q + c < lim)) {
        for (var tz = 0u; tz < kdims.z; tz += 1u) {
            for (var ty = 0u; ty < kdims.y; ty += 1u) {
                for (var tx = 0u; tx < kdims.x; tx += 1u) {
                    let tap = tx + kdims.x * (ty + kdims.y * tz);
                    let s = q - (vec3<i32>(i32(tx), i32(ty), i32(tz)) - c);
                    sum += taps[layer_base(u32(s.z)) + tap] * estimate[cell(u32(s.x), u32(s.y), u32(s.z))];
                }
            }
        }
    } else {
        let narrow = all(c < lim);
        for (var tz = 0u; tz < kdims.z; tz += 1u) {
            let sz = u32(reflect_axis(q.z - (i32(tz) - c.z), lim.z, narrow));
            let base_z = layer_base(sz);
            for (var ty = 0u; ty < kdims.y; ty += 1u) {
                let sy = u32(reflect_axis(q.y - (i32(ty) - c.y), lim.y, narrow));
                let row_off = i32(params.volume.x * (sy + params.volume.y * sz));
                let tap_row = base_z + kdims.x * (ty + kdims.y * tz);
                for (var tx = 0u; tx < kdims.x; tx += 1u) {
                    let sx = u32(reflect_axis(q.x - (i32(tx) - c.x), lim.x, narrow));
                    sum += taps[tap_row + tx] * estimate[u32(row_off) + sx];
                }
            }
        }
    }
    ratio[index] = measured[index] / max(sum, FLOOR);
}

@compute @workgroup_size(8, 8, 4)
fn update_pass(@builtin(global_invocation_id) global_id: vec3<u32>) {
    if (any(global_id >= params.dispatch_dims.xyz)) {
        return;
    }
    let id = global_id + params.dispatch_origin.xyz;
    if (any(id >= params.volume.xyz)) {
        return;
    }
    let kdims = params.kernel.xyz;
    let c = vec3<i32>(kdims / 2u);
    let lim = vec3<i32>(params.volume.xyz);
    let s = vec3<i32>(id);
    let base_layer = layer_base(id.z);
    let index = cell(id.x, id.y, id.z);
    if (params.bank.x == 1u && all(s >= c) && all(s + c < lim)) {
        var fast_corr = 0.0;
        var fast_norm = 0.0;
        let base = i32(index);
        let count = params.bank.z;
        var i = 0u;
        for (; i + 4u <= count; i += 4u) {
            let t0 = flat_taps[i];
            let t1 = flat_taps[i + 1u];
            let t2 = flat_taps[i + 2u];
            let t3 = flat_taps[i + 3u];
            fast_corr += t0.weight * ratio[u32(base + t0.offset)];
            fast_corr += t1.weight * ratio[u32(base + t1.offset)];
            fast_corr += t2.weight * ratio[u32(base + t2.offset)];
            fast_corr += t3.weight * ratio[u32(base + t3.offset)];
            fast_norm += t0.weight;
            fast_norm += t1.weight;
            fast_norm += t2.weight;
            fast_norm += t3.weight;
        }
        for (; i < count; i += 1u) {
            let t = flat_taps[i];
            fast_corr += t.weight * ratio[u32(base + t.offset)];
            fast_norm += t.weight;
        }
        updated[index] = estimate[index] * (fast_corr / max(fast_norm, FLOOR));
        return;
    }
    var corr = 0.0;
    var norm = 0.0;
    if (all(s >= c) && all(s + c < lim)) {
        for (var tz = 0u; tz < kdims.z; tz += 1u) {
            for (var ty = 0u; ty < kdims.y; ty += 1u) {
                for (var tx = 0u; tx < kdims.x; tx += 1u) {
                    let q = s + (vec3<i32>(i32(tx), i32(ty), i32(tz)) - c);
                    let tap = tx + kdims.x * (ty + kdims.y * tz);
                    let weight = taps[base_layer + tap];
                    corr += weight * ratio[cell(u32(q.x), u32(q.y), u32(q.z))];
                    norm += weight;
                }
            }
        }
    } else {
        var xs: array<i32, 64>;
        var ys: array<i32, 64>;
        var zs: array<i32, 64>;
        let nx = origins_axis(s.x, lim.x, i32(kdims.x), &xs);
        let ny = origins_axis(s.y, lim.y, i32(kdims.y), &ys);
        let nz = origins_axis(s.z, lim.z, i32(kdims.z), &zs);
        for (var iz = 0u; iz < nz; iz += 1u) {
            let mz = zs[iz];
            for (var iy = 0u; iy < ny; iy += 1u) {
                let my = ys[iy];
                for (var ix = 0u; ix < nx; ix += 1u) {
                    let mx = xs[ix];
                    for (var tz = 0u; tz < kdims.z; tz += 1u) {
                        let qz = mz + i32(tz) - c.z;
                        if (qz < 0 || qz >= lim.z) {
                            continue;
                        }
                        for (var ty = 0u; ty < kdims.y; ty += 1u) {
                            let qy = my + i32(ty) - c.y;
                            if (qy < 0 || qy >= lim.y) {
                                continue;
                            }
                            let lo_t = max(0, c.x - mx);
                            let hi_t = min(i32(kdims.x), lim.x - mx + c.x);
                            let tap_begin = base_layer + kdims.x * (ty + kdims.y * tz) + u32(lo_t);
                            let ratio_begin = cell(u32(mx + lo_t - c.x), u32(qy), u32(qz));
                            var tx = lo_t;
                            for (; tx < hi_t; tx += 1) {
                                let step = u32(tx - lo_t);
                                let weight = taps[tap_begin + step];
                                corr += weight * ratio[ratio_begin + step];
                                norm += weight;
                            }
                        }
                    }
                }
            }
        }
    }
    updated[index] = estimate[index] * (corr / max(norm, FLOOR));
}
