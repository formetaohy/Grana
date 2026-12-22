use std::fmt::Write as _;
use std::path::PathBuf;

const SIDE: usize = 64;
const COUNT: usize = SIDE * SIDE;
const HALF: usize = COUNT / 2;
const REACH: i32 = 8;
const SIGMA: f32 = 1.9;
const ROUNDS: usize = 4 * COUNT;
const SETTLED: f32 = 1.0e-4;

fn main() {
    let mut levels = build();
    let path = PathBuf::from(std::env::var("OUT_DIR").expect("a build script writes into OUT_DIR"))
        .join("pattern.rs");
    let mut source = String::with_capacity(COUNT * 4 + 64);
    write!(source, "const LEVELS: [u8; {COUNT}] = [").expect("a generated pattern holds its text");
    for (index, level) in levels.iter_mut().enumerate() {
        if index % 64 == 0 {
            source.push('\n');
        }
        write!(source, "{level},").expect("a generated pattern holds its text");
    }
    source.push_str("\n];\n");
    source.push_str(&format!(
        "const VALUES: [f32; {COUNT}] = scaled(LEVELS);\n\
         const fn scaled(levels: [u8; {COUNT}]) -> [f32; {COUNT}] {{\n\
         let mut values = [0.0; {COUNT}];\n\
         let mut index = 0;\n\
         while index < {COUNT} {{\n\
         values[index] = levels[index] as f32 / 255.0;\n\
         index += 1;\n\
         }}\n\
         values\n\
         }}\n"
    ));
    std::fs::write(&path, source).expect("a build script writes its generated pattern");
    println!("cargo:rerun-if-changed=build.rs");
}

fn build() -> Vec<u8> {
    let kernel = kernel();
    let mut pattern = pattern();
    let mut energy = of(&pattern, &kernel);
    relax(&mut pattern, &mut energy, &kernel);
    let prototype = pattern.clone();
    let mut rank = vec![0u32; COUNT];
    let mut value = HALF;
    while value > 0 {
        let tightest = cluster(&energy, &pattern);
        remove(&mut energy, &kernel, tightest);
        pattern[tightest] = false;
        value -= 1;
        rank[tightest] = value as u32;
    }
    pattern = prototype;
    let mut energy = of(&pattern, &kernel);
    for value in HALF..COUNT {
        let largest = void(&energy, &pattern);
        add(&mut energy, &kernel, largest);
        pattern[largest] = true;
        rank[largest] = value as u32;
    }
    let scale = 255.0 / COUNT as f32;
    rank.iter()
        .map(|value| ((*value as f32 + 0.5) * scale).round() as u8)
        .collect()
}

fn pattern() -> Vec<bool> {
    let mut order = (0..COUNT)
        .map(|point| (scramble(point as u64), point))
        .collect::<Vec<_>>();
    order.sort_unstable();
    let mut pattern = vec![false; COUNT];
    for (_, point) in order.into_iter().take(HALF) {
        pattern[point] = true;
    }
    pattern
}

fn scramble(value: u64) -> u64 {
    let mut state = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    state = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    state = (state ^ (state >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    state ^ (state >> 31)
}

fn kernel() -> Vec<(usize, f32)> {
    let mut kernel = Vec::with_capacity(((2 * REACH + 1) * (2 * REACH + 1)) as usize);
    for dy in -REACH..=REACH {
        for dx in -REACH..=REACH {
            let offset = wrap(dy) * SIDE + wrap(dx);
            let distance = (dx * dx + dy * dy) as f32;
            kernel.push((offset, (-distance / (2.0 * SIGMA * SIGMA)).exp()));
        }
    }
    kernel
}

fn wrap(step: i32) -> usize {
    step.rem_euclid(SIDE as i32) as usize
}

fn of(pattern: &[bool], kernel: &[(usize, f32)]) -> Vec<f32> {
    let mut energy = vec![0.0; COUNT];
    for (point, held) in pattern.iter().enumerate() {
        if *held {
            add(&mut energy, kernel, point);
        }
    }
    energy
}

fn add(energy: &mut [f32], kernel: &[(usize, f32)], point: usize) {
    for (offset, weight) in kernel {
        energy[point + offset - COUNT * usize::from(point + offset >= COUNT)] += weight;
    }
}

fn remove(energy: &mut [f32], kernel: &[(usize, f32)], point: usize) {
    for (offset, weight) in kernel {
        energy[point + offset - COUNT * usize::from(point + offset >= COUNT)] -= weight;
    }
}

fn cluster(energy: &[f32], pattern: &[bool]) -> usize {
    let mut best = 0;
    let mut seen = f32::NEG_INFINITY;
    for (point, held) in pattern.iter().enumerate() {
        if *held && energy[point] > seen {
            seen = energy[point];
            best = point;
        }
    }
    best
}

fn void(energy: &[f32], pattern: &[bool]) -> usize {
    let mut best = 0;
    let mut seen = f32::INFINITY;
    for (point, held) in pattern.iter().enumerate() {
        if !*held && energy[point] < seen {
            seen = energy[point];
            best = point;
        }
    }
    best
}

fn relax(pattern: &mut [bool], energy: &mut [f32], kernel: &[(usize, f32)]) {
    for _ in 0..ROUNDS {
        let tightest = cluster(energy, pattern);
        let held = energy[tightest];
        remove(energy, kernel, tightest);
        pattern[tightest] = false;
        let largest = void(energy, pattern);
        let gained = held - energy[largest];
        if largest == tightest || gained <= SETTLED {
            add(energy, kernel, tightest);
            pattern[tightest] = true;
            return;
        }
        add(energy, kernel, largest);
        pattern[largest] = true;
    }
}
