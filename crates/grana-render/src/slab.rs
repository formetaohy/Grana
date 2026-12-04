use grana_volume::{BRICK_SIDE, BrickCoord};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slab {
    pub(crate) axis: usize,
    pub(crate) low: u32,
    pub(crate) high: u32,
}

impl Slab {
    pub(crate) fn holds(self, coord: BrickCoord) -> bool {
        let value = match self.axis {
            0 => coord.x(),
            1 => coord.y(),
            _ => coord.z(),
        };
        value >= self.low / BRICK_SIDE && value <= (self.high - 1) / BRICK_SIDE
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    slabs: Vec<Slab>,
}

impl Plan {
    pub(crate) fn count(&self) -> usize {
        self.slabs.len()
    }

    pub(crate) fn slab(&self, index: usize) -> Slab {
        self.slabs[index]
    }
}

pub(crate) struct Request<'a> {
    pub(crate) dims: [u32; 3],
    pub(crate) grid: [u32; 3],
    pub(crate) eye: [f32; 3],
    pub(crate) capacity: usize,
    pub(crate) visible: &'a [u32],
    pub(crate) occupied: &'a dyn Fn(usize) -> bool,
}

pub(crate) fn plan(request: &Request<'_>) -> Option<Plan> {
    let Request {
        dims,
        grid,
        eye,
        capacity,
        visible,
        occupied,
    } = *request;
    assert!(capacity > 0, "a slab plan packs into a positive residency");
    let axis = axis(dims, grid, eye)?;
    let layers = grid[axis] as usize;
    let mut counts = vec![0usize; layers];
    for index in visible {
        if !occupied(*index as usize) {
            continue;
        }
        counts[coordinate(*index as usize, grid, axis)] += 1;
    }
    if counts.iter().any(|count| *count > capacity) {
        return None;
    }
    let descending = eye[axis] > dims[axis] as f32;
    let order = |rank: usize| match descending {
        true => layers - 1 - rank,
        false => rank,
    };
    let mut slabs = Vec::new();
    let mut packed = 0usize;
    let mut start = 0usize;
    for rank in 0..layers {
        let layer = order(rank);
        if packed > 0 && packed + counts[layer] > capacity {
            slabs.push(slab(axis, dims, order(start), order(rank - 1))?);
            start = rank;
            packed = 0;
        }
        packed += counts[layer];
    }
    slabs.push(slab(axis, dims, order(start), order(layers - 1))?);
    Some(Plan { slabs })
}

fn slab(axis: usize, dims: [u32; 3], first: usize, last: usize) -> Option<Slab> {
    let low = u32::try_from(first.min(last)).ok()? * BRICK_SIDE;
    let high = (u32::try_from(first.max(last)).ok()? + 1) * BRICK_SIDE;
    Some(Slab {
        axis,
        low,
        high: high.min(dims[axis].max(1)),
    })
}

fn axis(dims: [u32; 3], grid: [u32; 3], eye: [f32; 3]) -> Option<usize> {
    (0..3)
        .filter(|axis| eye[*axis] < 0.0 || eye[*axis] > dims[*axis] as f32)
        .max_by_key(|axis| grid[*axis])
}

fn coordinate(index: usize, grid: [u32; 3], axis: usize) -> usize {
    let columns = grid[0] as usize;
    let rows = grid[1] as usize;
    match axis {
        0 => index % columns,
        1 => (index / columns) % rows,
        _ => index / (columns * rows),
    }
}
