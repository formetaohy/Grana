use std::collections::HashMap;

const NUDGE: [f32; 2] = [1.0e-4, 3.7e-4];
const PARALLEL: f32 = 1.0e-12;

pub(crate) type Triangle = [[f32; 3]; 3];

pub(crate) fn sweep(
    triangles: &[Triangle],
    plane: usize,
    across: usize,
    down: usize,
    origin: [i64; 2],
    limit: [i64; 2],
    mut fill: impl FnMut([i64; 3]),
) {
    if (0..2).any(|slot| limit[slot] <= origin[slot]) {
        return;
    }
    let mut buckets = HashMap::<[i64; 2], Vec<u32>>::new();
    for (index, triangle) in triangles.iter().enumerate() {
        let mut range = [(0i64, 0i64); 2];
        let mut skipped = false;
        for (slot, axis) in [across, down].into_iter().enumerate() {
            let minimum = triangle
                .iter()
                .map(|point| point[axis])
                .fold(f32::INFINITY, f32::min);
            let maximum = triangle
                .iter()
                .map(|point| point[axis])
                .fold(f32::NEG_INFINITY, f32::max);
            let first = (minimum.floor() as i64).max(origin[slot]);
            let last = (maximum.floor() as i64).min(limit[slot] - 1);
            if last < first {
                skipped = true;
                break;
            }
            range[slot] = (first - origin[slot], last - origin[slot]);
        }
        if skipped {
            continue;
        }
        for down_index in range[1].0..=range[1].1 {
            for across_index in range[0].0..=range[0].1 {
                buckets
                    .entry([across_index, down_index])
                    .or_default()
                    .push(index as u32);
            }
        }
    }
    let mut columns: Vec<[i64; 2]> = buckets.keys().copied().collect();
    columns.sort_unstable_by_key(|column| (column[1], column[0]));
    let mut crossings: Vec<f32> = Vec::new();
    for column in columns {
        let Some(bucket) = buckets.remove(&column) else {
            continue;
        };
        let sample = [
            origin[0] as f32 + column[0] as f32 + 0.5 + NUDGE[0],
            origin[1] as f32 + column[1] as f32 + 0.5 + NUDGE[1],
        ];
        crossings.clear();
        for index in &bucket {
            let triangle = &triangles[*index as usize];
            let first = triangle[0];
            let second = triangle[1];
            let third = triangle[2];
            let double = (second[across] - first[across]) * (third[down] - first[down])
                - (third[across] - first[across]) * (second[down] - first[down]);
            if double.abs() < PARALLEL {
                continue;
            }
            let left = ((sample[0] - first[across]) * (third[down] - first[down])
                - (sample[1] - first[down]) * (third[across] - first[across]))
                / double;
            let right = ((second[across] - first[across]) * (sample[1] - first[down])
                - (second[down] - first[down]) * (sample[0] - first[across]))
                / double;
            let base = 1.0 - left - right;
            if left <= 0.0 || right <= 0.0 || base <= 0.0 {
                continue;
            }
            crossings.push(left * second[plane] + right * third[plane] + base * first[plane]);
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_unstable_by(f32::total_cmp);
        let mut cell = [0i64; 3];
        cell[across] = origin[0] + column[0];
        cell[down] = origin[1] + column[1];
        for pair in crossings.as_chunks::<2>().0 {
            let first = (pair[0] - 0.5).floor() as i64 + 1;
            let last = (pair[1] - 0.5).ceil() as i64 - 1;
            for position in first..=last {
                cell[plane] = position;
                fill(cell);
            }
        }
    }
}
