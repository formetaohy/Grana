use grana_volume::Level;
use rayon::prelude::*;

pub const HALO: u32 = 2;

const WORD: usize = 64;
const STREAM_BUDGET: u64 = 1 << 30;
const SCAN: i64 = 4;
const FACE: i64 = 2;
const EVIDENCE: i64 = 3;

fn tensor_of(level: Level) -> [f32; 9] {
    let matrix = level.basis().matrix();
    (matrix.transpose() * matrix).to_cols_array()
}

fn rows_of(width: usize) -> usize {
    width.div_ceil(WORD)
}

fn shift_row(source: &[u64], target: &mut [u64], dx: i64, width: usize) {
    let rows = rows_of(width);
    if dx == 0 {
        target.copy_from_slice(&source[..rows]);
    } else if dx > 0 {
        let step = dx as usize;
        let words = step / WORD;
        let bits = step % WORD;
        for target_word in 0..rows {
            let mut value = 0u64;
            if target_word >= words {
                let low = source[target_word - words];
                value |= low << bits;
                if bits != 0 && target_word > words {
                    value |= source[target_word - words - 1] >> (WORD - bits);
                }
            }
            target[target_word] = value;
        }
    } else {
        let step = (-dx) as usize;
        let words = step / WORD;
        let bits = step % WORD;
        for target_word in 0..rows {
            let mut value = 0u64;
            if target_word + words < rows {
                let high = source[target_word + words];
                value |= high >> bits;
                if bits != 0 && target_word + words + 1 < rows {
                    value |= source[target_word + words + 1] << (WORD - bits);
                }
            }
            target[target_word] = value;
        }
    }
    let tail = width % WORD;
    if tail != 0 {
        target[rows - 1] &= (1u64 << tail) - 1;
    }
}

fn translate(source: &[u64], width: usize, height: usize, dx: i64, dy: i64) -> Vec<u64> {
    let rows = rows_of(width);
    let mut out = vec![0u64; rows * height];
    for y in 0..height {
        let sy = y as i64 - dy;
        if sy < 0 || sy >= height as i64 {
            continue;
        }
        let line = sy as usize * rows;
        shift_row(
            &source[line..line + rows],
            &mut out[y * rows..y * rows + rows],
            dx,
            width,
        );
    }
    out
}

fn or_into(target: &mut [u64], source: &[u64]) {
    for (target, source) in target.iter_mut().zip(source) {
        *target |= source;
    }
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

fn bit(plane: &[u64], width: usize, x: usize, y: usize) -> bool {
    plane[rows_of(width) * y + x / WORD] & (1u64 << (x % WORD)) != 0
}

fn ellipsoid(step: [f32; 3]) -> Vec<[i64; 2]> {
    let radius = step[0].max(step[1]);
    let mut offsets = Vec::new();
    for y in -SCAN..=SCAN {
        for x in -SCAN..=SCAN {
            let delta = [x as f32 * step[0], y as f32 * step[1]];
            let squared = delta.iter().map(|value| value * value).sum::<f32>();
            if squared <= radius * radius * (1.0 + 1.0e-6) {
                offsets.push([x, y]);
            }
        }
    }
    assert!(
        offsets.contains(&[0, 0]),
        "a closing ellipsoid holds its center"
    );
    offsets
}

fn dilate_plane(plane: &[u64], footprint: &[[i64; 2]], width: usize, height: usize) -> Vec<u64> {
    let mut out = vec![0u64; rows_of(width) * height];
    for offset in footprint {
        let shifted = translate(plane, width, height, offset[0], offset[1]);
        or_into(&mut out, &shifted);
    }
    out
}

fn closing_fill(
    dilated: &[u64],
    center: &[u64],
    footprint: &[[i64; 2]],
    width: usize,
    height: usize,
) -> Vec<u64> {
    let mut eroded: Option<Vec<u64>> = None;
    for offset in footprint {
        let shifted = translate(dilated, width, height, -offset[0], -offset[1]);
        eroded = Some(match eroded {
            None => shifted,
            Some(held) => held.iter().zip(&shifted).map(|(a, b)| a & b).collect(),
        });
    }
    eroded
        .expect("a closing ellipsoid holds its center")
        .iter()
        .zip(center)
        .map(|(bit, present)| bit & !present)
        .collect()
}

fn spread_plane(plane: &[u64], width: usize, height: usize, radius: i64) -> Vec<u64> {
    let mut out = plane.to_vec();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx == 0 && dy == 0 {
                continue;
            }
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let shifted = translate(plane, width, height, dx, dy);
            or_into(&mut out, &shifted);
        }
    }
    out
}

fn column_empty(
    union_at: &dyn Fn(i64) -> Option<Vec<u64>>,
    z: i64,
    x: usize,
    y: usize,
    width: usize,
) -> bool {
    (-1i64..=1).all(|dz| match union_at(z + dz) {
        None => true,
        Some(plane) => !bit(&plane, width, x, y),
    })
}

fn continuation(
    union_at: &dyn Fn(i64) -> Option<Vec<u64>>,
    z: i64,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> bool {
    let occupied = |x: i64, y: i64, dz: i64| -> bool {
        if x < 0 || y < 0 || x >= width as i64 || y >= height as i64 {
            return false;
        }
        match union_at(z + dz) {
            None => false,
            Some(plane) => bit(&plane, width, x as usize, y as usize),
        }
    };
    let strike = |dx: i64, dy: i64| -> bool {
        for step in 1..=EVIDENCE {
            for dz in [-1i64, 1] {
                if occupied(x as i64 + dx * step, y as i64 + dy * step, dz) {
                    return true;
                }
            }
        }
        false
    };
    (strike(1, 0) && strike(-1, 0)) || (strike(0, 1) && strike(0, -1))
}

fn repair_fill(
    union_at: &dyn Fn(i64) -> Option<Vec<u64>>,
    z: i64,
    width: usize,
    height: usize,
) -> Vec<u64> {
    let rows = rows_of(width);
    let area = rows * height;
    let empty = vec![0u64; area];
    let below = union_at(z - 1).unwrap_or_else(|| empty.clone());
    let above = union_at(z + 1).unwrap_or_else(|| empty.clone());
    if below.iter().all(|word| *word == 0) || above.iter().all(|word| *word == 0) {
        return vec![0u64; area];
    }
    let below = spread_plane(&below, width, height, EVIDENCE);
    let above = spread_plane(&above, width, height, EVIDENCE);
    let mut out = vec![0u64; area];
    for y in 0..height {
        for x in 0..width {
            let index = rows * y + x / WORD;
            let mask = 1u64 << (x % WORD);
            if below[index] & mask == 0 || above[index] & mask == 0 {
                continue;
            }
            if bit(&union_at(z).unwrap_or_else(|| empty.clone()), width, x, y) {
                continue;
            }
            if !column_empty(union_at, z, x, y, width) {
                continue;
            }
            if !continuation(union_at, z, x, y, width, height) {
                continue;
            }
            out[index] |= mask;
        }
    }
    out
}

fn extent(read: &dyn Fn(i64, i64, i64) -> bool, at: [i64; 3], axis: usize) -> i64 {
    let mut total = 1i64;
    for sign in [-1i64, 1] {
        let mut step = 1i64;
        loop {
            if step >= SCAN {
                break;
            }
            let mut probe = at;
            probe[axis] += sign * step;
            if !read(probe[0], probe[1], probe[2]) {
                break;
            }
            total += 1;
            step += 1;
        }
    }
    total
}

fn weld(read: &dyn Fn(i64, i64, i64) -> bool, voxel: [usize; 3]) -> bool {
    let at = [voxel[0] as i64, voxel[1] as i64, voxel[2] as i64];
    for axis in 0..3 {
        let depth = match axis {
            2 => HALO as i64,
            _ => SCAN,
        };
        let mut hits = [None, None];
        for (side, sign) in [-1i64, 1].iter().enumerate() {
            for step in 1..=depth {
                let mut probe = at;
                probe[axis] += sign * step;
                if read(probe[0], probe[1], probe[2]) {
                    hits[side] = Some(probe);
                    break;
                }
            }
        }
        let (Some(lower), Some(upper)) = (hits[0], hits[1]) else {
            continue;
        };
        let perpendiculars: Vec<usize> = (0..3).filter(|other| *other != axis).collect();
        let facing = |hit: [i64; 3]| {
            if extent(read, hit, axis) > FACE {
                return false;
            }
            let mut tangential = 0usize;
            for first in [-1i64, 0, 1] {
                for second in [-1i64, 0, 1] {
                    if first == 0 && second == 0 {
                        continue;
                    }
                    let mut probe = hit;
                    probe[perpendiculars[0]] += first;
                    probe[perpendiculars[1]] += second;
                    if read(probe[0], probe[1], probe[2]) {
                        tangential += 1;
                    }
                }
            }
            tangential >= 5
        };
        if facing(lower) && facing(upper) {
            return true;
        }
    }
    false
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
    match best {
        Some((_, label)) => label,
        None => 1,
    }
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
    let probe = |x: i64, y: i64, at: i64| -> bool {
        if x < 0 || y < 0 || at < 0 || x >= width as i64 || y >= height as i64 {
            return false;
        }
        original_at(x as usize, y as usize, at as usize) != 0
    };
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
                if weld(&probe, [x, y, z]) {
                    continue;
                }
                out[y * width + x] = pick(original_at, width, height, [x, y, z], tensor);
            }
        }
    }
}

fn plane_fill(
    union_at: &dyn Fn(i64) -> Option<Vec<u64>>,
    center: &[u64],
    z: i64,
    footprint: &[[i64; 2]],
    width: usize,
    height: usize,
) -> Vec<u64> {
    let rows = rows_of(width);
    let area = rows * height;
    let empty = vec![0u64; area];
    let plane = union_at(z).unwrap_or_else(|| empty.clone());
    let dilated = dilate_plane(&plane, footprint, width, height);
    let mut closing = closing_fill(&dilated, center, footprint, width, height);
    for y in 0..height {
        for x in 0..width {
            let index = rows * y + x / WORD;
            let mask = 1u64 << (x % WORD);
            if closing[index] & mask == 0 {
                continue;
            }
            let coplanar = [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|(dx, dy)| {
                    let nx = x as i64 + dx;
                    let ny = y as i64 + dy;
                    nx >= 0
                        && ny >= 0
                        && nx < width as i64
                        && ny < height as i64
                        && bit(&plane, width, nx as usize, ny as usize)
                });
            if !coplanar {
                closing[index] &= !mask;
            }
        }
    }
    let mut fill = closing;
    let repair = repair_fill(union_at, z, width, height);
    or_into(&mut fill, &repair);
    let mut stacked = center.to_vec();
    for dz in [-1i64, 1] {
        if let Some(neighbor) = union_at(z + dz) {
            or_into(&mut stacked, &neighbor);
        }
    }
    for (fill, stacked) in fill.iter_mut().zip(&stacked) {
        *fill &= !stacked;
    }
    fill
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
    let footprint = ellipsoid(level.voxel());
    let original = labels.to_vec();
    let unions: Vec<Vec<u64>> = original
        .par_chunks_exact(plane)
        .map(|labels| union_of(labels, width, height))
        .collect();
    labels
        .par_chunks_exact_mut(plane)
        .enumerate()
        .for_each(|(z, out)| {
            let union_at = |at: i64| -> Option<Vec<u64>> {
                match (0..depth as i64).contains(&at) {
                    true => Some(unions[at as usize].clone()),
                    false => None,
                }
            };
            let fill = plane_fill(&union_at, &unions[z], z as i64, &footprint, width, height);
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
}

pub struct Stream {
    width: usize,
    height: usize,
    slots: Vec<Option<Slot>>,
    tensor: [f32; 9],
    footprint: Vec<[i64; 2]>,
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
            footprint: ellipsoid(level.voxel()),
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
        self.slots[slot] = Some(Slot {
            z,
            labels: plane.to_vec(),
            union: union_of(plane, self.width, self.height),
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

    fn union_plane(&self, at: i64) -> Option<Vec<u64>> {
        let first = self.first.expect("a stream emits after its first push");
        match (first as i64..=self.last as i64).contains(&at) {
            true => self.slots[(at as u32 % 5) as usize]
                .as_ref()
                .filter(|slot| slot.z == at as u32)
                .map(|slot| slot.union.clone()),
            false => None,
        }
    }

    fn emit(&mut self, z: u32) {
        let first = self.first.expect("a stream emits after its first push");
        let mut dense = self.slots[(z % 5) as usize]
            .as_ref()
            .filter(|slot| slot.z == z)
            .expect("a stream emits a plane it still holds")
            .labels
            .clone();
        let center = self.slots[(z % 5) as usize]
            .as_ref()
            .filter(|slot| slot.z == z)
            .expect("a stream emits a plane it still holds")
            .union
            .clone();
        let union_at = |at: i64| -> Option<Vec<u64>> { self.union_plane(at) };
        let fill = plane_fill(
            &union_at,
            &center,
            z as i64,
            &self.footprint,
            self.width,
            self.height,
        );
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
        self.ready.push_back((z, dense));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{Extent, Spacing};

    const EDGE: u32 = 16;

    fn level() -> Level {
        Level::new(Extent::new(EDGE, EDGE, EDGE), Spacing::new(1.0, 1.0, 1.0))
    }

    fn at(labels: &[u32], voxel: [u32; 3]) -> u32 {
        labels[(voxel[0] + EDGE * (voxel[1] + EDGE * voxel[2])) as usize]
    }

    fn blank() -> Vec<u32> {
        vec![0u32; (EDGE * EDGE * EDGE) as usize]
    }

    fn wall(labels: &mut [u32], x: u32) {
        for z in 6..10u32 {
            for y in 4..12u32 {
                labels[(x + EDGE * (y + EDGE * z)) as usize] = 1;
            }
        }
    }

    fn closed(labels: &[u32]) -> Vec<u32> {
        let mut dense = labels.to_vec();
        slab(&mut dense, [EDGE, EDGE, EDGE], level());
        let plane = (EDGE * EDGE) as usize;
        let mut streamed = vec![0u32; (EDGE * EDGE * EDGE) as usize];
        let mut stream = Stream::new(EDGE, EDGE, level());
        for z in 0..EDGE {
            stream.push(z, &labels[z as usize * plane..(z as usize + 1) * plane]);
            while let Some((zc, output)) = stream.pop() {
                streamed[zc as usize * plane..(zc as usize + 1) * plane].copy_from_slice(&output);
            }
        }
        for (zc, output) in stream.finish() {
            streamed[zc as usize * plane..(zc as usize + 1) * plane].copy_from_slice(&output);
        }
        assert_eq!(
            dense, streamed,
            "the slab closure matches the streaming closure"
        );
        dense
    }

    #[test]
    fn closing_leaves_a_gap_between_unconnected_membranes_open() {
        let mut labels = blank();
        wall(&mut labels, 7);
        wall(&mut labels, 9);
        assert_eq!(
            closed(&labels),
            labels,
            "a one voxel gap between unconnected membranes stays open"
        );
    }

    #[test]
    fn closing_seals_a_crack_inside_one_membrane() {
        let mut labels = blank();
        for z in 8..10u32 {
            for y in 4..12u32 {
                for x in 4..12u32 {
                    labels[(x + EDGE * (y + EDGE * z)) as usize] = 1;
                }
            }
        }
        let intact = labels.clone();
        for z in 8..10u32 {
            for y in 8..10u32 {
                for x in 8..10u32 {
                    labels[(x + EDGE * (y + EDGE * z)) as usize] = 0;
                }
            }
        }
        assert_ne!(labels, intact, "the crack removes voxels from the sheet");
        assert_eq!(
            closed(&labels),
            intact,
            "closing restores a cracked membrane to its intact labels"
        );
    }

    #[test]
    fn closing_seals_a_crack_across_a_corner_touching_membrane() {
        let mut labels = blank();
        for z in 8..10u32 {
            for y in 4..12u32 {
                for x in [4, 5, 6, 7, 9, 10, 11, 12] {
                    labels[(x + EDGE * (y + EDGE * z)) as usize] = 1;
                }
            }
        }
        labels[(8 + EDGE * (12 + EDGE * 7)) as usize] = 1;
        let closed = closed(&labels);
        for z in 8..10u32 {
            assert_eq!(
                at(&closed, [8, 10, z]),
                1,
                "the crack seals beside its corner-touching joint at z {z}"
            );
        }
    }
}
