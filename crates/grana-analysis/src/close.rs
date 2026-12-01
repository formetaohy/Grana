use std::ops::Range;

use grana_volume::Level;
use rayon::prelude::*;

const WORD: usize = 64;
const SCAN: i64 = 4;
const FACE: i64 = 2;
const EVIDENCE: i64 = 3;
const WELD: i64 = 2;

pub const HALO: u32 = (WELD + SCAN) as u32;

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
    below: &[u64],
    center: &[u64],
    above: &[u64],
    x: usize,
    y: usize,
    width: usize,
) -> bool {
    !bit(below, width, x, y) && !bit(center, width, x, y) && !bit(above, width, x, y)
}

fn continuation(
    below: &[u64],
    above: &[u64],
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> bool {
    let occupied = |x: i64, y: i64, plane: &[u64]| -> bool {
        if x < 0 || y < 0 || x >= width as i64 || y >= height as i64 {
            return false;
        }
        bit(plane, width, x as usize, y as usize)
    };
    let strike = |dx: i64, dy: i64| -> bool {
        for step in 1..=EVIDENCE {
            for plane in [below, above] {
                if occupied(x as i64 + dx * step, y as i64 + dy * step, plane) {
                    return true;
                }
            }
        }
        false
    };
    (strike(1, 0) && strike(-1, 0)) || (strike(0, 1) && strike(0, -1))
}

fn repair_fill(
    below: Option<&[u64]>,
    center: &[u64],
    above: Option<&[u64]>,
    width: usize,
    height: usize,
) -> Vec<u64> {
    let rows = rows_of(width);
    let area = rows * height;
    let (Some(below), Some(above)) = (below, above) else {
        return vec![0u64; area];
    };
    if below.iter().all(|word| *word == 0) || above.iter().all(|word| *word == 0) {
        return vec![0u64; area];
    }
    let spread_below = spread_plane(below, width, height, EVIDENCE);
    let spread_above = spread_plane(above, width, height, EVIDENCE);
    let mut out = vec![0u64; area];
    for y in 0..height {
        for x in 0..width {
            let index = rows * y + x / WORD;
            let mask = 1u64 << (x % WORD);
            if spread_below[index] & mask == 0 || spread_above[index] & mask == 0 {
                continue;
            }
            if bit(center, width, x, y) {
                continue;
            }
            if !column_empty(below, center, above, x, y, width) {
                continue;
            }
            if !continuation(below, above, x, y, width, height) {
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
            2 => WELD,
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
    below: Option<&[u64]>,
    center: &[u64],
    above: Option<&[u64]>,
    footprint: &[[i64; 2]],
    width: usize,
    height: usize,
) -> Vec<u64> {
    let rows = rows_of(width);
    let dilated = dilate_plane(center, footprint, width, height);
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
                        && bit(center, width, nx as usize, ny as usize)
                });
            if !coplanar {
                closing[index] &= !mask;
            }
        }
    }
    let mut fill = closing;
    let repair = repair_fill(below, center, above, width, height);
    or_into(&mut fill, &repair);
    let mut stacked = center.to_vec();
    for neighbor in [below, above].into_iter().flatten() {
        or_into(&mut stacked, neighbor);
    }
    for (fill, stacked) in fill.iter_mut().zip(&stacked) {
        *fill &= !stacked;
    }
    fill
}

pub fn slab(source: &[u32], closed: &mut [u32], extent: [u32; 3], level: Level, keep: Range<u32>) {
    let width = extent[0] as usize;
    let height = extent[1] as usize;
    let depth = extent[2] as usize;
    let plane = width * height;
    assert_eq!(
        source.len(),
        plane * depth,
        "a closing slab reads every voxel of its extent"
    );
    assert!(
        keep.start < keep.end && keep.end as usize <= depth,
        "a closing slab keeps a range of its own planes"
    );
    assert_eq!(
        closed.len(),
        plane * (keep.end - keep.start) as usize,
        "a closing slab writes exactly the planes it keeps"
    );
    let tensor = tensor_of(level);
    let footprint = ellipsoid(level.voxel());
    let first = keep.start as usize * plane;
    let last = keep.end as usize * plane;
    closed.copy_from_slice(&source[first..last]);
    let unions: Vec<Vec<u64>> = source
        .par_chunks_exact(plane)
        .map(|labels| union_of(labels, width, height))
        .collect();
    closed
        .par_chunks_exact_mut(plane)
        .enumerate()
        .for_each(|(index, out)| {
            let z = keep.start as usize + index;
            let below = z.checked_sub(1).map(|at| unions[at].as_slice());
            let above = (z + 1 < depth).then(|| unions[z + 1].as_slice());
            let fill = plane_fill(below, &unions[z], above, &footprint, width, height);
            let read = |x: usize, y: usize, at: usize| {
                if at >= depth {
                    return 0;
                }
                source[(at * height + y) * width + x]
            };
            apply(out, &read, z, &fill, width, height, &tensor);
        });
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
        let mut dense = vec![0u32; labels.len()];
        slab(labels, &mut dense, [EDGE, EDGE, EDGE], level(), 0..EDGE);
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
