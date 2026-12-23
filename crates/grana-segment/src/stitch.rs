use std::collections::HashMap;

const STITCH_THRESHOLD: f32 = 0.5;

pub(crate) fn link(labels: &mut [u32], width: usize, height: usize, depth: usize) {
    if depth < 2 {
        return;
    }
    let area = width * height;
    assert_eq!(labels.len(), area * depth, "labels cover the volume");
    let mut mmax = labels.iter().copied().max().unwrap_or(0);
    for plane in 0..depth - 1 {
        let lower_start = plane * area;
        let upper_start = (plane + 1) * area;
        let lower_max = labels[lower_start..upper_start]
            .iter()
            .copied()
            .max()
            .unwrap_or(0) as usize;
        let upper_max = labels[upper_start..upper_start + area]
            .iter()
            .copied()
            .max()
            .unwrap_or(0) as usize;
        if upper_max == 0 {
            continue;
        }
        let mut lower_areas = vec![0usize; lower_max + 1];
        let mut upper_areas = vec![0usize; upper_max + 1];
        let mut intersections = HashMap::<(u32, u32), usize>::new();
        for (lower, upper) in labels[lower_start..upper_start]
            .iter()
            .zip(&labels[upper_start..upper_start + area])
        {
            if *lower > 0 {
                lower_areas[*lower as usize] += 1;
            }
            if *upper > 0 {
                upper_areas[*upper as usize] += 1;
            }
            if *lower > 0 && *upper > 0 {
                *intersections.entry((*upper, *lower)).or_insert(0) += 1;
            }
        }
        let stride = lower_max + 1;
        let mut values = vec![0.0f32; upper_max * stride];
        for (upper, row) in values.chunks_mut(stride).enumerate().skip(1) {
            for (lower, slot) in row.iter_mut().enumerate().take(stride).skip(1) {
                let inter = *intersections
                    .get(&(upper as u32, lower as u32))
                    .unwrap_or(&0);
                if inter == 0 {
                    continue;
                }
                let union = upper_areas[upper] + lower_areas[lower] - inter;
                let iou = inter as f32 / union.max(1) as f32;
                if iou >= STITCH_THRESHOLD {
                    *slot = iou;
                }
            }
        }
        let mut column_max = vec![0.0f32; stride];
        for row in values.chunks_exact(stride) {
            for (target, value) in column_max.iter_mut().zip(row) {
                *target = target.max(*value);
            }
        }
        let mut lut = vec![0u32; upper_max + 1];
        for (entry, row) in lut.iter_mut().zip(values.chunks_exact(stride)).skip(1) {
            let mut best = 0.0f32;
            let mut chosen = 0u32;
            for (lower, (&value, &maximum)) in row.iter().zip(&column_max).enumerate().skip(1) {
                if value <= 0.0 || value < maximum {
                    continue;
                }
                if value > best {
                    best = value;
                    chosen = lower as u32;
                }
            }
            if chosen == 0 {
                mmax += 1;
                *entry = mmax;
            } else {
                *entry = chosen;
            }
        }
        for label in &mut labels[upper_start..upper_start + area] {
            *label = lut[*label as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iou_stitch_merges_matching_sections_and_keeps_disjoint_separate() {
        let mut overlap = vec![
            0, 1, 1, 0, // z0 y0
            0, 1, 1, 0, // z0 y1
            0, 1, 1, 0, // z1 y0
            0, 1, 1, 0, // z1 y1
        ];
        link(&mut overlap, 4, 2, 2);
        assert!(overlap.iter().all(|label| *label <= 1));
        assert!(overlap.contains(&1));

        let mut disjoint = vec![
            1, 1, 0, 0, // z0 y0
            1, 1, 0, 0, // z0 y1
            0, 0, 1, 1, // z1 y0: shares 2/6 IoU < 0.5 with both
            0, 0, 1, 1, // z1 y1
        ];
        link(&mut disjoint, 4, 2, 2);
        assert_ne!(disjoint[0], disjoint[10]);
    }
}
