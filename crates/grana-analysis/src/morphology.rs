use grana_volume::Level;

use crate::applied::AppliedRadius;

const CAP: u32 = u32::MAX / 4;

pub(crate) struct Element {
    offsets: Vec<([isize; 3], u32)>,
    radius: u32,
    reach: [u32; 3],
}

impl Element {
    pub(crate) fn new(level: Level, radius: AppliedRadius) -> Self {
        let spacing = level.spacing();
        let spacing = [spacing.x(), spacing.y(), spacing.z()];
        let narrowest = spacing.iter().copied().fold(f32::INFINITY, f32::min);
        let weights = spacing.map(|value| {
            (value / narrowest * crate::applied::RADIUS_QUANTUM)
                .round()
                .max(1.0) as i64
        });
        let mut offsets = Vec::with_capacity(13);
        for z in -1isize..=1 {
            for y in -1isize..=1 {
                for x in -1isize..=1 {
                    if x == 0 && y == 0 && z == 0 {
                        continue;
                    }
                    if z > 0 || (z == 0 && (y > 0 || (y == 0 && x > 0))) {
                        continue;
                    }
                    let squared = (x as i64 * weights[0]).pow(2)
                        + (y as i64 * weights[1]).pow(2)
                        + (z as i64 * weights[2]).pow(2);
                    offsets.push(([x, y, z], (squared as f64).sqrt().round().max(1.0) as u32));
                }
            }
        }
        Self {
            offsets,
            radius: radius.quantum(),
            reach: radius.reach(),
        }
    }

    pub(crate) fn reach(&self) -> [u32; 3] {
        self.reach
    }
}

pub(crate) fn open(
    mask: &mut [bool],
    scratch: &mut [bool],
    distance: &mut [u32],
    dims: [usize; 3],
    element: &Element,
) {
    erode(mask, scratch, distance, dims, element);
    dilate(scratch, mask, distance, dims, element);
}

pub(crate) fn close(
    mask: &mut [bool],
    scratch: &mut [bool],
    distance: &mut [u32],
    dims: [usize; 3],
    element: &Element,
) {
    dilate(mask, scratch, distance, dims, element);
    erode(scratch, mask, distance, dims, element);
}

fn erode(
    input: &[bool],
    output: &mut [bool],
    distance: &mut [u32],
    dims: [usize; 3],
    element: &Element,
) {
    measure(distance, dims, input, false, element);
    let radius = element.radius;
    for (slot, value) in output.iter_mut().enumerate() {
        *value = distance[slot] > radius;
    }
}

fn dilate(
    input: &[bool],
    output: &mut [bool],
    distance: &mut [u32],
    dims: [usize; 3],
    element: &Element,
) {
    measure(distance, dims, input, true, element);
    let radius = element.radius;
    for (slot, value) in output.iter_mut().enumerate() {
        *value = input[slot] || distance[slot] <= radius;
    }
}

fn measure(distance: &mut [u32], dims: [usize; 3], mask: &[bool], target: bool, element: &Element) {
    for (slot, value) in distance.iter_mut().enumerate() {
        *value = if mask[slot] == target { 0 } else { CAP };
    }
    sweep(distance, dims, element, false);
    sweep(distance, dims, element, true);
}

fn sweep(distance: &mut [u32], dims: [usize; 3], element: &Element, reverse: bool) {
    let strides = [1usize, dims[0], dims[0] * dims[1]];
    let reversed;
    let offsets = if reverse {
        reversed = element
            .offsets
            .iter()
            .map(|(offset, weight)| (offset.map(|value| -value), *weight))
            .collect::<Vec<_>>();
        &reversed
    } else {
        &element.offsets
    };
    super::chamfer::sweep(
        super::chamfer::Sweep {
            dims,
            strides,
            base: 0,
            margin: 0,
            offsets,
            reverse,
            distance,
        },
        |_| true,
        |value, weight| value.saturating_add(weight),
    );
}
