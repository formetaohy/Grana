const STITCH_THRESHOLD: f32 = 0.5;

pub(crate) fn link(
    labels: &mut [u32],
    width: usize,
    height: usize,
    depth: usize,
    offsets: &[u32],
) -> Vec<Vec<u32>> {
    let area = width * height;
    assert_eq!(labels.len(), area * depth, "labels cover the volume");
    assert_eq!(offsets.len(), depth, "every plane names its label base");
    let first_base = offsets[0];
    let first_max = labels[..area].iter().copied().max().unwrap_or(0);
    let mut maps = Vec::with_capacity(depth);
    maps.push((first_base..=first_max.max(first_base)).collect::<Vec<_>>());
    if depth < 2 {
        return maps;
    }
    let mut mmax = first_max;
    for (plane, &base) in offsets.iter().enumerate().skip(1).take(depth - 1) {
        let lower_start = (plane - 1) * area;
        let upper_start = plane * area;
        let upper_max = labels[upper_start..upper_start + area]
            .iter()
            .copied()
            .max()
            .unwrap_or(0);
        if upper_max <= base {
            maps.push(vec![0]);
            continue;
        }
        let local_max = (upper_max - base) as usize;
        let mut upper_areas = vec![0usize; local_max + 1];
        let mut lower_ids = Vec::new();
        for (lower_label, upper_label) in labels[lower_start..lower_start + area]
            .iter()
            .zip(&labels[upper_start..upper_start + area])
        {
            if *upper_label > base {
                upper_areas[(*upper_label - base) as usize] += 1;
            }
            if *lower_label > 0 {
                lower_ids.push(*lower_label);
            }
        }
        lower_ids.sort_unstable();
        lower_ids.dedup();
        let columns = lower_ids.len();
        let max_lower = lower_ids.last().copied().unwrap_or(0) as usize;
        let mut slot_of = vec![u32::MAX; max_lower + 1];
        for (slot, label) in lower_ids.iter().enumerate() {
            slot_of[*label as usize] = slot as u32;
        }
        let mut lower_areas = vec![0usize; columns];
        let mut intersections = vec![0usize; (local_max + 1) * columns];
        for (lower_label, upper_label) in labels[lower_start..lower_start + area]
            .iter()
            .zip(&labels[upper_start..upper_start + area])
        {
            if *lower_label == 0 {
                continue;
            }
            let slot = slot_of[*lower_label as usize] as usize;
            lower_areas[slot] += 1;
            if *upper_label > base {
                let local = (*upper_label - base) as usize;
                intersections[local * columns + slot] += 1;
            }
        }
        let mut values = vec![0.0f32; (local_max + 1) * columns];
        for local in 1..=local_max {
            for slot in 0..columns {
                let inter = intersections[local * columns + slot];
                if inter == 0 {
                    continue;
                }
                let union = upper_areas[local] + lower_areas[slot] - inter;
                let iou = inter as f32 / union.max(1) as f32;
                if iou >= STITCH_THRESHOLD {
                    values[local * columns + slot] = iou;
                }
            }
        }
        let mut column_max = vec![0.0f32; columns];
        for local in 1..=local_max {
            let row = &values[local * columns..(local + 1) * columns];
            for (slot, value) in row.iter().enumerate() {
                column_max[slot] = column_max[slot].max(*value);
            }
        }
        let mut lut = vec![0u32; local_max + 1];
        for local in 1..=local_max {
            let row = &values[local * columns..(local + 1) * columns];
            let mut best = 0.0f32;
            let mut chosen = 0u32;
            for (slot, &value) in row.iter().enumerate() {
                if value <= 0.0 || value < column_max[slot] {
                    continue;
                }
                if value > best {
                    best = value;
                    chosen = lower_ids[slot];
                }
            }
            if chosen == 0 {
                mmax += 1;
                lut[local] = mmax;
            } else {
                lut[local] = chosen;
            }
        }
        for label in &mut labels[upper_start..upper_start + area] {
            if *label == 0 {
                continue;
            }
            let local = (*label - base) as usize;
            *label = lut[local];
        }
        maps.push(lut);
    }
    maps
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
        let maps = link(&mut overlap, 4, 2, 2, &[0, 0]);
        assert!(overlap.iter().all(|label| *label <= 1));
        assert!(overlap.contains(&1));
        assert_eq!(maps[1][1], 1);

        let mut disjoint = vec![
            1, 1, 0, 0, // z0 y0
            1, 1, 0, 0, // z0 y1
            0, 0, 1, 1, // z1 y0: shares 2/6 IoU < 0.5 with both
            0, 0, 1, 1, // z1 y1
        ];
        let maps = link(&mut disjoint, 4, 2, 2, &[0, 0]);
        assert_ne!(disjoint[0], disjoint[10]);
        assert_eq!(maps[1][1], 2);
    }

    #[test]
    fn a_long_stack_links_by_plane_local_labels_without_quadratic_growth() {
        let width = 8;
        let height = 8;
        let depth = 600;
        let mut labels = vec![0u32; width * height * depth];
        let mut offsets = Vec::with_capacity(depth);
        let mut offset = 0u32;
        for plane in 0..depth {
            offsets.push(offset);
            for y in 0..height {
                for x in 0..width {
                    let label = if x < 4 {
                        offset + 1
                    } else if y < 4 {
                        offset + 2
                    } else {
                        0
                    };
                    labels[plane * width * height + y * width + x] = label;
                }
            }
            offset += 2;
        }
        let maps = link(&mut labels, width, height, depth, &offsets);
        assert_eq!(maps.len(), depth);
        let objects: std::collections::BTreeSet<u32> =
            labels.iter().copied().filter(|label| *label > 0).collect();
        assert_eq!(objects.len(), 2, "the stack holds exactly two columns");
    }
}
