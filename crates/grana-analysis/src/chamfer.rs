pub(crate) struct Sweep<'a, T> {
    pub dims: [usize; 3],
    pub strides: [usize; 3],
    pub base: usize,
    pub margin: isize,
    pub offsets: &'a [([isize; 3], u32)],
    pub reverse: bool,
    pub distance: &'a mut [T],
}

pub(crate) fn sweep<T: Copy + Ord>(
    sweep: Sweep<'_, T>,
    active: impl Fn(usize) -> bool,
    add: impl Fn(T, u32) -> T,
) {
    let Sweep {
        dims,
        strides,
        base,
        margin,
        offsets,
        reverse,
        distance,
    } = sweep;
    let low = -margin;
    for step_z in 0..dims[2] {
        let z = if reverse {
            dims[2] - 1 - step_z
        } else {
            step_z
        };
        for step_y in 0..dims[1] {
            let y = if reverse {
                dims[1] - 1 - step_y
            } else {
                step_y
            };
            for step_x in 0..dims[0] {
                let x = if reverse {
                    dims[0] - 1 - step_x
                } else {
                    step_x
                };
                let index = base + strides[0] * x + strides[1] * y + strides[2] * z;
                if !active(index) {
                    continue;
                }
                let mut best = distance[index];
                for (offset, weight) in offsets {
                    let reached = [
                        x as isize + offset[0],
                        y as isize + offset[1],
                        z as isize + offset[2],
                    ];
                    if (0..3).any(|axis| {
                        reached[axis] < low || reached[axis] > dims[axis] as isize - 1 + margin
                    }) {
                        continue;
                    }
                    let neighbour = (base as isize
                        + strides[0] as isize * reached[0]
                        + strides[1] as isize * reached[1]
                        + strides[2] as isize * reached[2])
                        as usize;
                    let candidate = add(distance[neighbour], *weight);
                    if candidate < best {
                        best = candidate;
                    }
                }
                distance[index] = best;
            }
        }
    }
}
