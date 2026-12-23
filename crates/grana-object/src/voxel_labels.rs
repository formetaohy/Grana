#[derive(Clone, Debug, PartialEq)]
pub struct VoxelLabels {
    level: usize,
    origin: [u32; 3],
    extent: [u32; 3],
    slots: u32,
    runs: Vec<[u32; 4]>,
}

impl VoxelLabels {
    pub fn from_labels(
        level: usize,
        origin: [u32; 3],
        extent: [u32; 3],
        labels: &[u32],
        slots: u32,
        slot_of: &[u32],
    ) -> Self {
        assert!(
            extent.iter().all(|side| *side > 0),
            "label extent is positive"
        );
        assert!(slots > 0, "a label map holds at least one slot");
        let volume = extent[0] as usize * extent[1] as usize * extent[2] as usize;
        assert_eq!(labels.len(), volume, "labels cover the label extent");
        assert!(
            slot_of.iter().all(|slot| *slot <= slots),
            "the slot lookup stays within the slot count"
        );
        assert!(
            labels.iter().all(|value| (*value as usize) < slot_of.len()),
            "the slot lookup covers every source label value"
        );
        let width = extent[0] as usize;
        let mut runs = Vec::new();
        for (row, values) in labels.chunks_exact(width).enumerate() {
            let row = u32::try_from(row).expect("row index fits u32");
            let mut index = 0usize;
            while index < width {
                let mapped = slot_of[values[index] as usize];
                if mapped == 0 {
                    index += 1;
                    continue;
                }
                let start = index;
                index += 1;
                while index < width && slot_of[values[index] as usize] == mapped {
                    index += 1;
                }
                runs.push([row, start as u32, index as u32, mapped - 1]);
            }
        }
        Self {
            level,
            origin,
            extent,
            slots,
            runs,
        }
    }

    pub fn from_parts(
        level: usize,
        origin: [u32; 3],
        extent: [u32; 3],
        slots: u32,
        runs: Vec<[u32; 4]>,
    ) -> Option<Self> {
        if extent.contains(&0) {
            return None;
        }
        let rows = (extent[1] as u64) * (extent[2] as u64);
        let mut last_row = None;
        let mut last_end = 0u32;
        for run in &runs {
            let [row, start, end, slot] = *run;
            if end <= start || end > extent[0] || slot >= slots || u64::from(row) >= rows {
                return None;
            }
            if let Some(previous) = last_row
                && (row < previous || (row == previous && start < last_end))
            {
                return None;
            }
            last_row = Some(row);
            last_end = end;
        }
        Some(Self {
            level,
            origin,
            extent,
            slots,
            runs,
        })
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn origin(&self) -> [u32; 3] {
        self.origin
    }

    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn slots(&self) -> u32 {
        self.slots
    }

    pub fn runs(&self) -> &[[u32; 4]] {
        &self.runs
    }

    pub fn bytes(&self) -> u64 {
        (self.runs.len() * size_of::<[u32; 4]>()) as u64 + 32
    }

    pub fn render(&self, origin: [u32; 3], extent: [u32; 3], assign: &[u32]) -> Vec<u32> {
        assert_eq!(assign.len(), self.slots as usize, "assign maps every slot");
        assert!(
            extent.iter().all(|side| *side > 0),
            "render extent is positive"
        );
        let [width, height, depth] = extent.map(|side| side as usize);
        let mut out = vec![0u32; width * height * depth];
        let overlap: [std::ops::Range<u32>; 3] = std::array::from_fn(|axis| {
            let low = origin[axis].max(self.origin[axis]);
            let high = (origin[axis] as u64 + extent[axis] as u64)
                .min(self.origin[axis] as u64 + self.extent[axis] as u64)
                as u32;
            low..high
        });
        if overlap.iter().any(|range| range.start >= range.end) {
            return out;
        }
        for z in overlap[2].clone() {
            for y in overlap[1].clone() {
                let local_row = (z - self.origin[2]) * self.extent[1] + (y - self.origin[1]);
                let first = self.runs.partition_point(|run| run[0] < local_row);
                let row_base =
                    width * ((y - origin[1]) as usize + height * (z - origin[2]) as usize);
                for run in self.runs[first..]
                    .iter()
                    .take_while(|run| run[0] == local_row)
                {
                    let value = assign[run[3] as usize];
                    if value == 0 {
                        continue;
                    }
                    let run_start = u64::from(self.origin[0]) + u64::from(run[1]);
                    let run_end = u64::from(self.origin[0]) + u64::from(run[2]);
                    let start = run_start.max(u64::from(overlap[0].start));
                    let end = run_end.min(u64::from(overlap[0].end));
                    if start >= end {
                        continue;
                    }
                    let left = (start - u64::from(origin[0])) as usize;
                    let right = (end - u64::from(origin[0])) as usize;
                    out[row_base + left..row_base + right].fill(value);
                }
            }
        }
        out
    }

    pub fn retain(&self, keep: &[bool]) -> Self {
        assert_eq!(keep.len(), self.slots as usize, "keep covers every slot");
        let mut remap = vec![u32::MAX; self.slots as usize];
        let mut slots = 0u32;
        for (slot, kept) in keep.iter().enumerate() {
            if *kept {
                remap[slot] = slots;
                slots += 1;
            }
        }
        let mut runs: Vec<[u32; 4]> = Vec::new();
        for run in &self.runs {
            let slot = remap[run[3] as usize];
            if slot == u32::MAX {
                continue;
            }
            if let Some(last) = runs.last_mut()
                && last[0] == run[0]
                && last[2] == run[1]
                && last[3] == slot
            {
                last[2] = run[2];
                continue;
            }
            runs.push([run[0], run[1], run[2], slot]);
        }
        Self {
            level: self.level,
            origin: self.origin,
            extent: self.extent,
            slots,
            runs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voxel_labels_preserve_slots_across_crops_and_visibility() {
        let raw = [0, 10, 10, 0, 0, 10, 0, 20, 20, 20, 0, 10, 0, 0, 10, 10];
        let mut slot_of = vec![0u32; 21];
        slot_of[10] = 1;
        slot_of[20] = 2;
        let labels = VoxelLabels::from_labels(0, [5, 6, 0], [4, 2, 2], &raw, 2, &slot_of);
        assert_eq!(labels.runs().len(), 6);
        let full = labels.render([5, 6, 0], [4, 2, 2], &[7, 9]);
        assert_eq!(full, vec![0, 7, 7, 0, 0, 7, 0, 9, 9, 9, 0, 7, 0, 0, 7, 7]);
        let shifted = labels.render([6, 7, 1], [3, 1, 1], &[7, 9]);
        assert_eq!(shifted, vec![0, 7, 7]);
        let kept = labels.retain(&[false, true]);
        assert_eq!(kept.slots(), 1);
        assert_eq!(
            kept.render([5, 6, 0], [4, 2, 2], &[5]),
            vec![0, 0, 0, 0, 0, 0, 0, 5, 5, 5, 0, 0, 0, 0, 0, 0]
        );
        let none = labels.retain(&[false, false]);
        assert_eq!(none.slots(), 0);
        assert_eq!(none.render([5, 6, 0], [4, 2, 2], &[]), vec![0; 16]);
    }
}
