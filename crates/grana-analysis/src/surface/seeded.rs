use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque};
use std::ops::Range;

use grana_base::fault::Fault;
use grana_base::sync::Cancel;

use super::SolidMask;
use crate::detection::DetectionImage;

const CHECK: usize = 1 << 16;

pub(super) struct FixedLabels {
    start: [u32; 3],
    dims: [usize; 3],
    values: Vec<u32>,
    labels: usize,
}

impl FixedLabels {
    pub(super) fn label(&self, voxel: [i64; 3]) -> u32 {
        let local = [0, 1, 2].map(|axis| voxel[axis] - i64::from(self.start[axis]));
        if (0..3).any(|axis| local[axis] < 0 || local[axis] >= self.dims[axis] as i64) {
            return 0;
        }
        let index = local[0] as usize
            + self.dims[0] * (local[1] as usize + self.dims[1] * local[2] as usize);
        self.values[index]
    }

    pub(super) fn labels(&self) -> usize {
        self.labels
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Entry {
    key: u32,
    label: u32,
    index: u32,
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key
            .cmp(&other.key)
            .then_with(|| self.index.cmp(&other.index))
            .then_with(|| self.label.cmp(&other.label))
    }
}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn sortable(value: f32) -> Option<u32> {
    value.is_finite().then(|| {
        let bits = value.to_bits();
        if bits & 0x8000_0000 != 0 {
            !bits
        } else {
            bits | 0x8000_0000
        }
    })
}

pub(super) fn watershed(
    image: &DetectionImage,
    solid: &SolidMask,
    anchor: [i64; 3],
    cover: &[Range<u32>; 3],
    seeds: &[[i64; 3]],
    cancel: &Cancel,
    reference: f32,
) -> Result<Option<FixedLabels>, Fault> {
    let slab = image
        .slab(cover[2].clone())
        .expect("the seeded watershed reads the detection cover");
    let dims = slab.dims();
    let total = dims[0] * dims[1] * dims[2];
    let values = slab.values();
    let start = [cover[0].start, cover[1].start, cover[2].start];
    let mut labels = vec![0u32; total];
    let mut heap = BinaryHeap::new();
    for (index, seed) in seeds.iter().enumerate() {
        let local = [0, 1, 2].map(|axis| seed[axis] - i64::from(start[axis]));
        if (0..3).any(|axis| local[axis] < 0 || local[axis] >= dims[axis] as i64) {
            continue;
        }
        let slot = local[0] as usize + dims[0] * (local[1] as usize + dims[1] * local[2] as usize);
        if labels[slot] != 0 {
            continue;
        }
        labels[slot] = index as u32 + 1;
        let voxel = *seed;
        for axis in 0..3 {
            for step in [-1i64, 1] {
                let mut next = voxel;
                next[axis] += step;
                let at = [0, 1, 2].map(|axis| next[axis] - i64::from(start[axis]));
                if (0..3).any(|axis| at[axis] < 0 || at[axis] >= dims[axis] as i64) {
                    continue;
                }
                let neighbour =
                    at[0] as usize + dims[0] * (at[1] as usize + dims[1] * at[2] as usize);
                if labels[neighbour] != 0 || !solid.get(next, anchor) {
                    continue;
                }
                let Some(key) = sortable(values[neighbour]) else {
                    continue;
                };
                heap.push(Entry {
                    key,
                    label: index as u32 + 1,
                    index: neighbour as u32,
                });
            }
        }
    }
    let mut visited = 0usize;
    let mut sums = vec![0.0f64; seeds.len() + 1];
    let mut counts = vec![0u64; seeds.len() + 1];
    while let Some(entry) = heap.pop() {
        visited += 1;
        if visited.is_multiple_of(CHECK) && cancel.cancelled() {
            return Ok(None);
        }
        let slot = entry.index as usize;
        if labels[slot] != 0 {
            continue;
        }
        labels[slot] = entry.label;
        if entry.label >= 1 && (entry.label as usize) < sums.len() {
            sums[entry.label as usize] += f64::from(values[slot]);
            counts[entry.label as usize] += 1;
        }
        let voxel = [
            i64::from(start[0]) + (slot % dims[0]) as i64,
            i64::from(start[1]) + ((slot / dims[0]) % dims[1]) as i64,
            i64::from(start[2]) + (slot / (dims[0] * dims[1])) as i64,
        ];
        for axis in 0..3 {
            for direction in [-1i64, 1] {
                let mut next = voxel;
                next[axis] += direction;
                let at = [0, 1, 2].map(|axis| next[axis] - i64::from(start[axis]));
                if (0..3).any(|axis| at[axis] < 0 || at[axis] >= dims[axis] as i64) {
                    continue;
                }
                let neighbour =
                    at[0] as usize + dims[0] * (at[1] as usize + dims[1] * at[2] as usize);
                if labels[neighbour] != 0 || !solid.get(next, anchor) {
                    continue;
                }
                let Some(key) = sortable(values[neighbour]) else {
                    continue;
                };
                heap.push(Entry {
                    key,
                    label: entry.label,
                    index: neighbour as u32,
                });
            }
        }
    }
    let mut seeded_means = (1..=seeds.len())
        .filter(|label| counts[*label] > 0)
        .map(|label| sums[label] / counts[label] as f64)
        .collect::<Vec<_>>();
    seeded_means.sort_by(f64::total_cmp);
    let auto_floor = match seeded_means.get(seeded_means.len() / 2) {
        Some(median) => f64::from(reference) + 0.5 * (*median - f64::from(reference)),
        None => f64::from(reference),
    };
    let mut next_label = seeds.len() as u32 + 1;
    {
        let mut queue = VecDeque::new();
        let mut members = Vec::new();
        let mut filled = 0usize;
        for start_slot in 0..total {
            if labels[start_slot] != 0 {
                continue;
            }
            let voxel = [
                i64::from(start[0]) + (start_slot % dims[0]) as i64,
                i64::from(start[1]) + ((start_slot / dims[0]) % dims[1]) as i64,
                i64::from(start[2]) + (start_slot / (dims[0] * dims[1])) as i64,
            ];
            if !solid.get(voxel, anchor) {
                continue;
            }
            members.clear();
            labels[start_slot] = u32::MAX;
            members.push(start_slot as u32);
            queue.push_back(start_slot as u32);
            let mut sum = f64::from(values[start_slot]);
            let mut count = 1u64;
            while let Some(slot) = queue.pop_front() {
                filled += 1;
                if filled.is_multiple_of(CHECK) && cancel.cancelled() {
                    return Ok(None);
                }
                let slot = slot as usize;
                let voxel = [
                    i64::from(start[0]) + (slot % dims[0]) as i64,
                    i64::from(start[1]) + ((slot / dims[0]) % dims[1]) as i64,
                    i64::from(start[2]) + (slot / (dims[0] * dims[1])) as i64,
                ];
                for axis in 0..3 {
                    for step in [-1i64, 1] {
                        let mut next = voxel;
                        next[axis] += step;
                        let at = [0, 1, 2].map(|axis| next[axis] - i64::from(start[axis]));
                        if (0..3).any(|axis| at[axis] < 0 || at[axis] >= dims[axis] as i64) {
                            continue;
                        }
                        let neighbour =
                            at[0] as usize + dims[0] * (at[1] as usize + dims[1] * at[2] as usize);
                        if labels[neighbour] != 0 || !solid.get(next, anchor) {
                            continue;
                        }
                        labels[neighbour] = u32::MAX;
                        members.push(neighbour as u32);
                        sum += f64::from(values[neighbour]);
                        count += 1;
                        queue.push_back(neighbour as u32);
                    }
                }
            }
            if sum / count as f64 >= auto_floor {
                let label = next_label;
                next_label += 1;
                for member in &members {
                    labels[*member as usize] = label;
                }
            } else {
                for member in &members {
                    labels[*member as usize] = 0;
                }
            }
        }
    }
    Ok(Some(FixedLabels {
        start,
        dims,
        values: labels,
        labels: next_label as usize - 1,
    }))
}
