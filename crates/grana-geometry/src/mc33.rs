use crate::mc33_table::ALL_TABLES;

pub const CENTER: u8 = 12;

pub const CORNER: [[i64; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [1, 1, 0],
    [0, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [1, 1, 1],
    [0, 1, 1],
];

pub const EDGE_CORNER: [[usize; 2]; 12] = [
    [0, 1],
    [1, 2],
    [2, 3],
    [3, 0],
    [4, 5],
    [5, 6],
    [6, 7],
    [7, 4],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

const VEGA_CORNER: [usize; 8] = [0, 3, 7, 4, 1, 2, 6, 5];

const VEGA_EDGE: [u8; 12] = [3, 11, 7, 8, 1, 10, 5, 9, 0, 2, 6, 4];

pub struct Facet {
    pub triples: [[u8; 3]; 16],
    pub count: usize,
}

fn negative(value: f32) -> bool {
    value.to_bits() & 0x8000_0000 != 0
}

fn face_test(face: usize, v: &[f32; 8]) -> u32 {
    match face {
        0 => {
            if v[0] * v[5] < v[1] * v[4] {
                0x48
            } else {
                0x84
            }
        }
        1 => {
            if v[1] * v[6] < v[2] * v[5] {
                0x24
            } else {
                0x42
            }
        }
        2 => {
            if v[3] * v[6] < v[2] * v[7] {
                0x21
            } else {
                0x12
            }
        }
        3 => {
            if v[0] * v[7] < v[3] * v[4] {
                0x18
            } else {
                0x81
            }
        }
        4 => {
            if v[0] * v[2] < v[1] * v[3] {
                0x50
            } else {
                0xA0
            }
        }
        _ => {
            if v[4] * v[6] < v[5] * v[7] {
                0x05
            } else {
                0x0A
            }
        }
    }
}

fn face_tests(ind: u32, v: &[f32; 8]) -> [i32; 6] {
    let mut face = [0i32; 6];
    if ind & 0x80 != 0 {
        face[0] = if ind & 0xCC == 0x84 {
            if v[0] * v[5] < v[1] * v[4] { -1 } else { 1 }
        } else {
            0
        };
        face[3] = if ind & 0x99 == 0x81 {
            if v[0] * v[7] < v[3] * v[4] { -1 } else { 1 }
        } else {
            0
        };
        face[4] = if ind & 0xF0 == 0xA0 {
            if v[0] * v[2] < v[1] * v[3] { -1 } else { 1 }
        } else {
            0
        };
    } else {
        face[0] = if ind & 0xCC == 0x48 {
            if v[0] * v[5] < v[1] * v[4] { 1 } else { -1 }
        } else {
            0
        };
        face[3] = if ind & 0x99 == 0x18 {
            if v[0] * v[7] < v[3] * v[4] { 1 } else { -1 }
        } else {
            0
        };
        face[4] = if ind & 0xF0 == 0x50 {
            if v[0] * v[2] < v[1] * v[3] { 1 } else { -1 }
        } else {
            0
        };
    }
    if ind & 0x02 != 0 {
        face[1] = if ind & 0x66 == 0x42 {
            if v[1] * v[6] < v[2] * v[5] { -1 } else { 1 }
        } else {
            0
        };
        face[2] = if ind & 0x33 == 0x12 {
            if v[3] * v[6] < v[2] * v[7] { -1 } else { 1 }
        } else {
            0
        };
        face[5] = if ind & 0x0F == 0x0A {
            if v[4] * v[6] < v[5] * v[7] { -1 } else { 1 }
        } else {
            0
        };
    } else {
        face[1] = if ind & 0x66 == 0x24 {
            if v[1] * v[6] < v[2] * v[5] { 1 } else { -1 }
        } else {
            0
        };
        face[2] = if ind & 0x33 == 0x21 {
            if v[3] * v[6] < v[2] * v[7] { 1 } else { -1 }
        } else {
            0
        };
        face[5] = if ind & 0x0F == 0x05 {
            if v[4] * v[6] < v[5] * v[7] { 1 } else { -1 }
        } else {
            0
        };
    }
    face
}

fn interior_test(i: u32, flag13: u32, v: &[f32; 8]) -> u32 {
    let at = v[4] - v[0];
    let bt = v[5] - v[1];
    let ct = v[6] - v[2];
    let dt = v[7] - v[3];
    let a = at * ct - bt * dt;
    if negative(a) {
        if i & 0x01 != 0 {
            return 0;
        }
    } else if i & 0x01 == 0 || a == 0.0 {
        return 0;
    }
    let t = 0.5 * (v[3] * bt - v[2] * at + v[1] * dt - v[0] * ct) / a;
    if t > 0.0 && t < 1.0 {
        let at = v[0] + at * t;
        let bt = v[1] + bt * t;
        let mut ct = v[2] + ct * t;
        let mut dt = v[3] + dt * t;
        ct *= at;
        dt *= bt;
        if i & 0x01 != 0 {
            if ct < dt && !negative(dt) {
                return u32::from(negative(bt) == negative(v[i as usize])) + flag13;
            }
        } else if ct > dt && !negative(ct) {
            return u32::from(negative(at) == negative(v[i as usize])) + flag13;
        }
    }
    0
}

fn pattern_offset(i: u32, v: &[f32; 8]) -> (usize, bool) {
    let (c, m);
    if i & 0x80 != 0 {
        c = ALL_TABLES[(i ^ 0xFF) as usize];
        m = c & 0x800 == 0;
    } else {
        c = ALL_TABLES[i as usize];
        m = c & 0x800 != 0;
    }
    let mut k = u32::from(c & 0x7FF);
    let probe = if m { i } else { i ^ 0xFF };
    let base: usize = match c >> 12 {
        0 => k as usize,
        1 => {
            if probe & face_test((k >> 2) as usize, v) != 0 {
                183 + (k << 1) as usize
            } else {
                159 + k as usize
            }
        }
        2 => {
            if interior_test(k, 0, v) != 0 {
                239 + 6 * k as usize
            } else {
                231 + (k << 1) as usize
            }
        }
        3 => {
            if probe & face_test((k % 6) as usize, v) != 0 {
                575 + 5 * k as usize
            } else if interior_test(k / 6, 0, v) != 0 {
                407 + 7 * k as usize
            } else {
                335 + 3 * k as usize
            }
        }
        4 => {
            let f = face_tests(probe, v);
            match f.iter().sum::<i32>() {
                -3 => 695 + 3 * k as usize,
                -1 => {
                    (if f[4] + f[5] < 0 {
                        if f[0] + f[2] < 0 { 759 } else { 799 }
                    } else {
                        719
                    }) + 5 * k as usize
                }
                1 => {
                    (if f[4] + f[5] < 0 {
                        983
                    } else if f[0] + f[2] < 0 {
                        839
                    } else {
                        911
                    }) + 9 * k as usize
                }
                _ => {
                    if interior_test(k >> 1, 0, v) != 0 {
                        1095 + 9 * k as usize
                    } else {
                        1055 + 5 * k as usize
                    }
                }
            }
        }
        5 => {
            let f = face_tests(probe, v);
            match f.iter().sum::<i32>() {
                -2 => {
                    let joined = if k == 2 {
                        interior_test(0, 0, v) != 0
                    } else {
                        interior_test(0, 0, v) != 0
                            || interior_test(if k != 0 { 1 } else { 3 }, 0, v) != 0
                    };
                    if joined {
                        1213 + (k << 3) as usize
                    } else {
                        1189 + (k << 2) as usize
                    }
                }
                0 => (if f[(2 + k) as usize] < 0 { 1261 } else { 1285 }) + (k << 3) as usize,
                _ => {
                    let joined = if k == 2 {
                        interior_test(1, 0, v) != 0
                    } else {
                        interior_test(2, 0, v) != 0
                            || interior_test(if k != 0 { 3 } else { 1 }, 0, v) != 0
                    };
                    if joined {
                        1237 + (k << 3) as usize
                    } else {
                        1201 + (k << 2) as usize
                    }
                }
            }
        }
        6 => {
            let f = face_tests(probe, v);
            match f.iter().sum::<i32>() {
                -2 => {
                    if interior_test((0xDA010C >> (k << 1)) & 3, 0, v) != 0 {
                        1453 + (k << 3) as usize
                    } else {
                        1357 + (k << 2) as usize
                    }
                }
                0 => (if f[(k >> 1) as usize] < 0 { 1645 } else { 1741 }) + (k << 3) as usize,
                _ => {
                    if interior_test((0xA7B7E5 >> (k << 1)) & 3, 0, v) != 0 {
                        1549 + (k << 3) as usize
                    } else {
                        1405 + (k << 2) as usize
                    }
                }
            }
        }
        _ => {
            let f = face_tests(165, v);
            match f.iter().sum::<i32>().abs() {
                0 => {
                    k = (u32::from(f[1] < 0) << 1) | u32::from(f[5] < 0);
                    if f[0] * f[1] == f[5] {
                        2157 + 12 * k as usize
                    } else {
                        let c = interior_test(k, 1, v) as i32;
                        (2285
                            + if c != 0 {
                                10 * k as i32 - 40 * c
                            } else {
                                6 * k as i32
                            }) as usize
                    }
                }
                2 => {
                    let mut base = 1917
                        + 10 * ((if f[0] < 0 {
                            i32::from(f[2] > 0)
                        } else {
                            12 + i32::from(f[2] < 0)
                        }) + if f[1] < 0 {
                            i32::from(f[3] < 0)
                        } else {
                            6 + i32::from(f[3] > 0)
                        }) as usize;
                    if f[4] > 0 {
                        base += 30;
                    }
                    base
                }
                4 => {
                    let mut key = (21 + 11 * f[0] + 4 * f[1] + 3 * f[2] + 2 * f[3] + f[4]) as u32;
                    if key >> 4 != 0 {
                        key -= if key & 32 != 0 { 20 } else { 10 };
                    }
                    1845 + 3 * key as usize
                }
                _ => (1839 + 2 * f[0]) as usize,
            }
        }
    };
    (base, !m)
}

pub fn triangles(values: &[f32; 8]) -> Facet {
    let mut facet = Facet {
        triples: [[0; 3]; 16],
        count: 0,
    };
    let mut v = [0.0f32; 8];
    let mut ind = 0u32;
    for corner in 0..8 {
        v[corner] = -values[VEGA_CORNER[corner]];
        if negative(v[corner]) {
            ind |= 1 << (7 - corner);
        }
    }
    if ind == 0 || ind == 0xFF {
        return facet;
    }
    let (base, reverse) = pattern_offset(ind, &v);
    let mut cursor = base + 1;
    loop {
        let packed = ALL_TABLES[cursor];
        cursor += 1;
        let mut triple = [0u8; 3];
        for (slot, digit) in triple.iter_mut().enumerate() {
            let raw = (packed >> (4 * slot)) & 0xF;
            *digit = if raw == 12 {
                CENTER
            } else {
                VEGA_EDGE[raw as usize]
            };
        }
        if reverse {
            triple.swap(0, 1);
        }
        facet.triples[facet.count] = triple;
        facet.count += 1;
        if packed & 0xF000 == 0 {
            break;
        }
    }
    facet
}
