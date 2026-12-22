use super::Grid;
use super::neighbour;

pub(super) fn thin(mask: &mut [u8], grid: &Grid) {
    if grid.dims[2] == 1 {
        thin_planar(mask, grid);
    } else {
        thin_volume(mask, grid);
    }
}

pub(super) fn rejects_sheet(mask: &[u8], grid: &Grid, distance: &[u16]) -> bool {
    let mut foreground = 0usize;
    let mut slabs = 0usize;
    let stride = grid.stride;
    let unit = grid.unit();
    for index in 0..mask.len() {
        if mask[index] == 0 {
            continue;
        }
        foreground += 1;
        let open = neighbour::faces(mask, index, stride).count_ones();
        if open <= 2 && grid.radius(distance[index]) >= 1.5 * unit {
            slabs += 1;
        }
    }
    foreground > 0 && 2 * slabs > foreground
}

fn foreground(mask: &[u8]) -> Vec<usize> {
    mask.iter()
        .enumerate()
        .filter_map(|(index, value)| (*value != 0).then_some(index))
        .collect()
}

fn thin_planar(mask: &mut [u8], grid: &Grid) {
    let row = grid.stride[1];
    let mut pixels = foreground(mask);
    let mut doomed = Vec::new();
    loop {
        let mut changed = false;
        for first in [true, false] {
            doomed.clear();
            for &index in &pixels {
                if guo_hall(mask, index, row, first) {
                    doomed.push(index);
                }
            }
            if doomed.is_empty() {
                continue;
            }
            changed = true;
            for index in doomed.drain(..) {
                mask[index] = 0;
            }
        }
        if !changed {
            break;
        }
        pixels.retain(|index| mask[*index] != 0);
    }
}

fn guo_hall(mask: &[u8], index: usize, row: usize, first: bool) -> bool {
    let north = mask[index - row] != 0;
    let north_east = mask[index - row + 1] != 0;
    let east = mask[index + 1] != 0;
    let south_east = mask[index + row + 1] != 0;
    let south = mask[index + row] != 0;
    let south_west = mask[index + row - 1] != 0;
    let west = mask[index - 1] != 0;
    let north_west = mask[index - row - 1] != 0;
    let transitions = usize::from(!north && (north_east || east))
        + usize::from(!east && (south_east || south))
        + usize::from(!south && (south_west || west))
        + usize::from(!west && (north_west || north));
    if transitions != 1 {
        return false;
    }
    let first_pair = usize::from(north_west || north)
        + usize::from(north_east || east)
        + usize::from(south_east || south)
        + usize::from(south_west || west);
    let second_pair = usize::from(north || north_east)
        + usize::from(east || south_east)
        + usize::from(south || south_west)
        + usize::from(west || north_west);
    if !(2..=3).contains(&first_pair.min(second_pair)) {
        return false;
    }
    if first {
        !((south || south_west || !north_west) && west)
    } else {
        !((north || north_east || !south_east) && east)
    }
}

fn thin_volume(mask: &mut [u8], grid: &Grid) {
    let stride = grid.stride;
    let directions = [
        [1isize, 0, 0],
        [-1, 0, 0],
        [0, 1, 0],
        [0, -1, 0],
        [0, 0, 1],
        [0, 0, -1],
    ];
    let offsets = directions.map(|direction| {
        direction[0] * stride[0] as isize
            + direction[1] * stride[1] as isize
            + direction[2] * stride[2] as isize
    });
    let mut pixels = foreground(mask);
    let mut doomed = Vec::new();
    loop {
        let mut changed = false;
        for offset in offsets {
            doomed.clear();
            for &index in &pixels {
                let neighbour_index = (index as isize + offset) as usize;
                if mask[neighbour_index] != 0 {
                    continue;
                }
                if neighbour::simple(mask, index, stride) {
                    doomed.push(index);
                }
            }
            if doomed.is_empty() {
                continue;
            }
            changed = true;
            for index in doomed.drain(..) {
                mask[index] = 0;
            }
        }
        if !changed {
            break;
        }
        pixels.retain(|index| mask[*index] != 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_volume::{Extent, Level, Spacing};

    fn grid(width: u32, height: u32) -> Grid {
        let padded = [width + 2, height + 2, 3];
        let stride = [
            1,
            padded[0] as usize,
            padded[0] as usize * padded[1] as usize,
        ];
        Grid {
            dims: [width, height, 1],
            padded,
            stride,
            placement: Level::new(Extent::new(width, height, 1), Spacing::new(1.0, 1.0, 1.0)),
            spacing: [1.0, 1.0, 1.0],
            extent: [width, height, 1],
            step: [1, 1, 1],
        }
    }

    fn at(grid: &Grid, x: i32, y: i32) -> usize {
        grid.stride[2] + grid.stride[1] * (y as usize + 1) + x as usize + 1
    }

    fn paint(mask: &mut [u8], grid: &Grid, points: impl IntoIterator<Item = (i32, i32)>) {
        for (x, y) in points {
            if (0..grid.dims[0] as i32).contains(&x) && (0..grid.dims[1] as i32).contains(&y) {
                mask[at(grid, x, y)] = 1;
            }
        }
    }

    fn endpoints_and_branches(mask: &[u8], grid: &Grid) -> (usize, usize, usize) {
        let row = grid.stride[1];
        let mut endpoints = 0;
        let mut branches = 0;
        let mut total = 0;
        for y in 0..grid.dims[1] as usize {
            for x in 0..grid.dims[0] as usize {
                let index = at(grid, x as i32, y as i32);
                if mask[index] == 0 {
                    continue;
                }
                total += 1;
                let mut degree = 0;
                for dy in -1isize..=1 {
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let target = (index as isize + dx + dy * row as isize) as usize;
                        if mask[target] != 0 {
                            degree += 1;
                        }
                    }
                }
                match degree {
                    0..=1 => endpoints += 1,
                    2 => {}
                    _ => branches += 1,
                }
            }
        }
        (endpoints, branches, total)
    }

    #[test]
    fn planar_thinning_keeps_junctions_and_endpoints() {
        let grid = grid(32, 32);
        let mut mask = vec![0u8; grid.stride[2] * grid.padded[2] as usize];
        for step in 0..12 {
            for offset in -1..=1 {
                paint(
                    &mut mask,
                    &grid,
                    [
                        (16 + offset, 4 + step),
                        (16 - step, 16 + step),
                        (16 + step, 16 + step),
                    ],
                );
            }
        }
        thin(&mut mask, &grid);
        let (endpoints, branches, total) = endpoints_and_branches(&mask, &grid);
        assert_eq!(endpoints, 3);
        assert!((1..=2).contains(&branches));
        assert!(total > 30);
    }

    #[test]
    fn planar_thinning_preserves_thick_segment() {
        let grid = grid(32, 32);
        let mut mask = vec![0u8; grid.stride[2] * grid.padded[2] as usize];
        for y in 14..=17 {
            for x in 4..=28 {
                paint(&mut mask, &grid, [(x, y)]);
            }
        }
        thin(&mut mask, &grid);
        let (endpoints, branches, total) = endpoints_and_branches(&mask, &grid);
        assert_eq!(endpoints, 2);
        assert_eq!(branches, 0);
        assert!((20..=26).contains(&total));
    }
}
