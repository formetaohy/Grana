use grana_volume::Level;
use rayon::prelude::*;

pub const HALO: u32 = 2;

const WORD: usize = 64;
const STREAM_BUDGET: u64 = 1 << 30;

fn tensor_of(level: Level) -> [f32; 9] {
    let matrix = level.basis().matrix();
    (matrix.transpose() * matrix).to_cols_array()
}

fn rows_of(width: usize) -> usize {
    width.div_ceil(WORD)
}

fn shift_row(source: &[u64], target: &mut [u64], dx: i64, width: usize) {
    let rows = rows_of(width);
    match dx.cmp(&0) {
        std::cmp::Ordering::Equal => target.copy_from_slice(&source[..rows]),
        std::cmp::Ordering::Greater => {
            let mut carry = 0u64;
            for word in 0..rows {
                let next = source[word] >> (WORD - 1);
                target[word] = (source[word] << 1) | carry;
                carry = next;
            }
        }
        std::cmp::Ordering::Less => {
            let mut carry = 0u64;
            for word in (0..rows).rev() {
                let next = source[word] << (WORD - 1);
                target[word] = (source[word] >> 1) | carry;
                carry = next;
            }
        }
    }
    let tail = width % WORD;
    if tail != 0 {
        target[rows - 1] &= (1u64 << tail) - 1;
    }
}

fn horizontal(
    source: &[u64],
    width: usize,
    height: usize,
    fold: impl Fn(u64, u64) -> u64,
) -> Vec<u64> {
    let rows = rows_of(width);
    let mut out = vec![0u64; rows * height];
    for y in 0..height {
        let line = y * rows;
        let mut left = vec![0u64; rows];
        let mut right = vec![0u64; rows];
        shift_row(&source[line..line + rows], &mut left, 1, width);
        shift_row(&source[line..line + rows], &mut right, -1, width);
        for word in 0..rows {
            out[line + word] = fold(fold(source[line + word], left[word]), right[word]);
        }
    }
    out
}

fn vertical(
    source: &[u64],
    width: usize,
    height: usize,
    fold: impl Fn(u64, u64) -> u64,
) -> Vec<u64> {
    let rows = rows_of(width);
    let mut out = vec![0u64; rows * height];
    for y in 0..height {
        for word in 0..rows {
            let mut value = source[y * rows + word];
            if y > 0 {
                value = fold(value, source[(y - 1) * rows + word]);
            }
            if y + 1 < height {
                value = fold(value, source[(y + 1) * rows + word]);
            }
            out[y * rows + word] = value;
        }
    }
    out
}

fn xy_dilate(source: &[u64], width: usize, height: usize) -> Vec<u64> {
    let rows = rows_of(width);
    if source.iter().all(|word| *word == 0) {
        return vec![0u64; rows * height];
    }
    vertical(
        &horizontal(source, width, height, |a, b| a | b),
        width,
        height,
        |a, b| a | b,
    )
}

fn xy_erode(source: &[u64], width: usize, height: usize) -> Vec<u64> {
    if source.iter().all(|word| *word == 0) {
        return source.to_vec();
    }
    vertical(
        &horizontal(source, width, height, |a, b| a & b),
        width,
        height,
        |a, b| a & b,
    )
}

fn union_of(labels: &[u32], width: usize, height: usize) -> Vec<u64> {
    let rows = rows_of(width);
    let mut bits = vec![0u64; rows * height];
    for (index, label) in labels.iter().enumerate() {
        if *label == 0 {
            continue;
        }
        let x = index % width;
        let y = index / width;
        bits[rows * y + x / WORD] |= 1u64 << (x % WORD);
    }
    bits
}

fn or_into(target: &mut [u64], source: &[u64]) {
    for (target, source) in target.iter_mut().zip(source) {
        *target |= source;
    }
}

fn close_plane(
    dilated: &[&[u64]; 5],
    center: &[u64],
    width: usize,
    height: usize,
) -> Option<Vec<u64>> {
    let rows = rows_of(width);
    let area = rows * height;
    let mut layer = vec![0u64; area];
    let mut fill: Option<Vec<u64>> = None;
    for offset in 0..3 {
        layer.fill(0);
        or_into(&mut layer, dilated[offset]);
        or_into(&mut layer, dilated[offset + 1]);
        or_into(&mut layer, dilated[offset + 2]);
        let eroded = xy_erode(&layer, width, height);
        let closed: Vec<u64> = eroded
            .iter()
            .zip(center)
            .map(|(bit, present)| bit & !present)
            .collect();
        fill = Some(match fill {
            None => closed,
            Some(held) => held.iter().zip(&closed).map(|(a, b)| a & b).collect(),
        });
    }
    let fill = fill.expect("three erosions close one plane");
    match fill.iter().any(|word| *word != 0) {
        true => Some(fill),
        false => None,
    }
}

fn pick(
    original_at: &dyn Fn(usize, usize, usize) -> u32,
    width: usize,
    height: usize,
    voxel: [usize; 3],
    tensor: &[f32; 9],
) -> u32 {
    let mut best: Option<(f32, u32)> = None;
    for dz in -1i64..=1 {
        for dy in -1i64..=1 {
            for dx in -1i64..=1 {
                let at = [
                    voxel[0] as i64 + dx,
                    voxel[1] as i64 + dy,
                    voxel[2] as i64 + dz,
                ];
                if at[0] < 0
                    || at[1] < 0
                    || at[2] < 0
                    || at[0] as usize >= width
                    || at[1] as usize >= height
                {
                    continue;
                }
                let x = at[0] as usize;
                let y = at[1] as usize;
                let label = original_at(x, y, at[2] as usize);
                if label == 0 {
                    continue;
                }
                let delta = [dx as f32, dy as f32, dz as f32];
                let mut distance = 0.0f32;
                for axis in 0..3 {
                    for other in 0..3 {
                        distance += delta[axis] * tensor[other * 3 + axis] * delta[other];
                    }
                }
                let replace = match best {
                    None => true,
                    Some((held, id)) => distance < held || (distance == held && label < id),
                };
                if replace {
                    best = Some((distance, label));
                }
            }
        }
    }
    best.expect("a closed fill voxel neighbours an original label")
        .1
}

fn apply(
    out: &mut [u32],
    original_at: &dyn Fn(usize, usize, usize) -> u32,
    z: usize,
    fill: &[u64],
    width: usize,
    height: usize,
    tensor: &[f32; 9],
) {
    let rows = rows_of(width);
    for y in 0..height {
        for word in 0..rows {
            let mut bits = fill[rows * y + word];
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let x = word * WORD + bit;
                if x >= width {
                    break;
                }
                out[y * width + x] = pick(original_at, width, height, [x, y, z], tensor);
            }
        }
    }
}

pub fn slab(labels: &mut [u32], extent: [u32; 3], level: Level) {
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let depth = extent[2] as usize;
    let plane = width * height;
    assert_eq!(
        labels.len(),
        plane * depth,
        "a closing slab holds every voxel of its extent"
    );
    let tensor = tensor_of(level);
    let original = labels.to_vec();
    let dilated: Vec<Vec<u64>> = original
        .par_chunks_exact(plane)
        .map(|labels| xy_dilate(&union_of(labels, width, height), width, height))
        .collect();
    let unions: Vec<Vec<u64>> = original
        .par_chunks_exact(plane)
        .map(|labels| union_of(labels, width, height))
        .collect();
    labels
        .par_chunks_exact_mut(plane)
        .enumerate()
        .for_each(|(z, out)| {
            let empty = vec![0u64; rows_of(width) * height];
            let layers: [&[u64]; 5] = std::array::from_fn(|offset| {
                let at = z as i64 + offset as i64 - 2;
                match (0..depth as i64).contains(&at) {
                    true => dilated[at as usize].as_slice(),
                    false => empty.as_slice(),
                }
            });
            let Some(fill) = close_plane(&layers, &unions[z], width, height) else {
                return;
            };
            let read = |x: usize, y: usize, at: usize| {
                if at >= depth {
                    return 0;
                }
                original[(at * height + y) * width + x]
            };
            apply(out, &read, z, &fill, width, height, &tensor);
        });
}

struct Slot {
    z: u32,
    labels: Vec<u32>,
    union: Vec<u64>,
    dilated: Vec<u64>,
}

pub struct Stream {
    width: usize,
    height: usize,
    slots: Vec<Option<Slot>>,
    tensor: [f32; 9],
    first: Option<u32>,
    last: u32,
    next_emit: u32,
    ready: std::collections::VecDeque<(u32, Vec<u32>)>,
}

impl Stream {
    pub fn new(width: u32, height: u32, level: Level) -> Self {
        let width = width as usize;
        let height = height as usize;
        let plane = width as u64 * height as u64;
        assert!(
            plane > 0 && 5 * 4 * plane <= STREAM_BUDGET,
            "a closing stream holds five planes inside its memory budget"
        );
        Self {
            width,
            height,
            slots: std::iter::repeat_with(|| None).take(5).collect(),
            tensor: tensor_of(level),
            first: None,
            last: 0,
            next_emit: 0,
            ready: std::collections::VecDeque::new(),
        }
    }

    pub fn push(&mut self, z: u32, plane: &[u32]) {
        assert_eq!(
            plane.len(),
            self.width * self.height,
            "a pushed plane holds every voxel of its row"
        );
        match self.first {
            None => {
                self.first = Some(z);
                self.next_emit = z;
            }
            Some(_) => assert_eq!(
                z,
                self.last + 1,
                "a closing stream ingests strictly continuous planes"
            ),
        }
        self.last = z;
        let slot = (z % 5) as usize;
        let union = union_of(plane, self.width, self.height);
        let dilated = xy_dilate(&union, self.width, self.height);
        self.slots[slot] = Some(Slot {
            z,
            labels: plane.to_vec(),
            union,
            dilated,
        });
        while self.next_emit + 2 <= z {
            self.emit(self.next_emit);
            self.next_emit += 1;
        }
    }

    pub fn pop(&mut self) -> Option<(u32, Vec<u32>)> {
        self.ready.pop_front()
    }

    pub fn finish(&mut self) -> Vec<(u32, Vec<u32>)> {
        if self.first.is_none() {
            return Vec::new();
        }
        while self.next_emit <= self.last {
            self.emit(self.next_emit);
            self.next_emit += 1;
        }
        self.ready.drain(..).collect()
    }

    fn emit(&mut self, z: u32) {
        let first = self.first.expect("a stream emits after its first push");
        let mut dense = self.slots[(z % 5) as usize]
            .as_ref()
            .filter(|slot| slot.z == z)
            .expect("a stream emits a plane it still holds")
            .labels
            .clone();
        let empty = vec![0u64; rows_of(self.width) * self.height];
        let layers: [&[u64]; 5] = std::array::from_fn(|offset| {
            let at = z as i64 + offset as i64 - 2;
            match (first as i64..=self.last as i64).contains(&at) {
                true => self.slots[(at as u32 % 5) as usize]
                    .as_ref()
                    .filter(|slot| slot.z == at as u32)
                    .map_or(empty.as_slice(), |slot| slot.dilated.as_slice()),
                false => empty.as_slice(),
            }
        });
        let center = self.slots[(z % 5) as usize]
            .as_ref()
            .filter(|slot| slot.z == z)
            .expect("a stream emits a plane it still holds")
            .union
            .clone();
        if let Some(fill) = close_plane(&layers, &center, self.width, self.height) {
            let read = |x: usize, y: usize, at: usize| -> u32 {
                let absolute = first + at as u32;
                self.slots[(absolute % 5) as usize]
                    .as_ref()
                    .filter(|slot| slot.z == absolute)
                    .map_or(0, |slot| slot.labels[y * self.width + x])
            };
            apply(
                &mut dense,
                &read,
                (z - first) as usize,
                &fill,
                self.width,
                self.height,
                &self.tensor,
            );
        }
        self.ready.push_back((z, dense));
    }
}
