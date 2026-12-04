use grana_volume::PADDED_SIDE;

const RUN_MINIMUM: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slots {
    grid: [u32; 3],
    capacity: usize,
}

impl Slots {
    pub(crate) fn limit(max_dimension: u32) -> usize {
        limit(max_dimension)
    }

    pub(crate) fn fitting(wanted: usize, max_dimension: u32) -> Self {
        let limit = limit(max_dimension);
        let wanted = wanted.clamp(1, limit * limit * limit);
        let mut best = Self {
            grid: [1, 1, 1],
            capacity: 1,
        };
        for across in 1..=limit.min(wanted) {
            let per = wanted / across;
            if per == 0 {
                break;
            }
            let down = isqrt(per).min(limit);
            let deep = (per / down).min(limit);
            let capacity = across * down * deep;
            if capacity > best.capacity
                || (capacity == best.capacity && across > best.grid[0] as usize)
            {
                best = Self {
                    grid: [across as u32, down as u32, deep as u32],
                    capacity,
                };
            }
        }
        best
    }

    pub(crate) fn covering(wanted: usize, max_dimension: u32) -> Result<Self, String> {
        let limit = limit(max_dimension);
        let held = limit * limit * limit;
        if wanted > held {
            return Err(format!(
                "the render needs {wanted} brick slots at full detail, but this device holds at most {held}"
            ));
        }
        let wanted = wanted.max(1);
        let across = limit.min(wanted.max(RUN_MINIMUM));
        let per = wanted.div_ceil(across);
        let down = ceil_sqrt(per).min(limit);
        let deep = per.div_ceil(down).min(limit);
        Ok(Self {
            grid: [across as u32, down as u32, deep as u32],
            capacity: across * down * deep,
        })
    }

    pub(crate) fn grid(self) -> [u32; 3] {
        self.grid
    }

    pub(crate) fn capacity(self) -> usize {
        self.capacity
    }
}

fn limit(max_dimension: u32) -> usize {
    (max_dimension / PADDED_SIDE).max(1) as usize
}

fn isqrt(value: usize) -> usize {
    let mut root = (value as f64).sqrt() as usize;
    while root > 0 && root * root > value {
        root -= 1;
    }
    while (root + 1) * (root + 1) <= value {
        root += 1;
    }
    root.max(1)
}

fn ceil_sqrt(value: usize) -> usize {
    let root = isqrt(value);
    if root * root == value { root } else { root + 1 }
}
