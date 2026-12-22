pub(super) const COUNT: usize = 26;

pub(super) const OFFSET: [[isize; 3]; COUNT] = offsets();

pub(super) const ADJACENT: [u32; COUNT] = adjacent(1);

pub(super) const SIX_ADJACENT: [u32; COUNT] = adjacent(2);

pub(super) const HALF: [usize; 13] = half();

pub(super) const FACE: [usize; 6] = face();

const fn offsets() -> [[isize; 3]; COUNT] {
    let mut table = [[0isize; 3]; COUNT];
    let mut index = 0;
    let mut z = -1isize;
    while z <= 1 {
        let mut y = -1isize;
        while y <= 1 {
            let mut x = -1isize;
            while x <= 1 {
                if x != 0 || y != 0 || z != 0 {
                    table[index] = [x, y, z];
                    index += 1;
                }
                x += 1;
            }
            y += 1;
        }
        z += 1;
    }
    table
}

const fn adjacent(kind: u8) -> [u32; COUNT] {
    let mut table = [0u32; COUNT];
    let mut left = 0;
    while left < COUNT {
        let mut right = 0;
        while right < COUNT {
            if left != right {
                let mut reach = 0isize;
                let mut changed = 0;
                let mut axis = 0;
                while axis < 3 {
                    let delta = OFFSET[left][axis] - OFFSET[right][axis];
                    let magnitude = if delta < 0 { -delta } else { delta };
                    if magnitude > reach {
                        reach = magnitude;
                    }
                    if magnitude != 0 {
                        changed += 1;
                    }
                    axis += 1;
                }
                let joined = if kind == 1 {
                    reach <= 1
                } else {
                    reach == 1 && changed == 1
                };
                if joined {
                    table[left] |= 1u32 << right;
                }
            }
            right += 1;
        }
        left += 1;
    }
    table
}

const fn half() -> [usize; 13] {
    let mut table = [0usize; 13];
    let mut index = 0;
    let mut found = 0;
    while index < COUNT {
        let offset = OFFSET[index];
        if offset[2] > 0 || (offset[2] == 0 && (offset[1] > 0 || (offset[1] == 0 && offset[0] > 0)))
        {
            table[found] = index;
            found += 1;
        }
        index += 1;
    }
    table
}

const fn face() -> [usize; 6] {
    let mut table = [0usize; 6];
    let mut index = 0;
    let mut found = 0;
    while index < COUNT {
        let offset = OFFSET[index];
        let reach = (if offset[0] < 0 { -offset[0] } else { offset[0] })
            + (if offset[1] < 0 { -offset[1] } else { offset[1] })
            + (if offset[2] < 0 { -offset[2] } else { offset[2] });
        if reach == 1 {
            table[found] = index;
            found += 1;
        }
        index += 1;
    }
    table
}

pub(super) fn components(mut neighbours: u32) -> u32 {
    connected(&mut neighbours, &ADJACENT)
}

pub(super) fn six_components(mut neighbours: u32) -> u32 {
    connected(&mut neighbours, &SIX_ADJACENT)
}

fn connected(neighbours: &mut u32, table: &[u32; COUNT]) -> u32 {
    let mut count = 0;
    while *neighbours != 0 {
        count += 1;
        let mut stack = 1u32 << neighbours.trailing_zeros();
        *neighbours &= !stack;
        while stack != 0 {
            let position = stack.trailing_zeros();
            stack &= stack - 1;
            let joined = table[position as usize] & *neighbours;
            *neighbours &= !joined;
            stack |= joined;
        }
    }
    count
}

pub(super) fn faces(mask: &[u8], index: usize, stride: [usize; 3]) -> u32 {
    let mut neighbours = 0u32;
    for (position, offset) in FACE.iter().enumerate() {
        let neighbour = OFFSET[*offset];
        let target = (index as isize
            + neighbour[0] * stride[0] as isize
            + neighbour[1] * stride[1] as isize
            + neighbour[2] * stride[2] as isize) as usize;
        if mask[target] != 0 {
            neighbours |= 1u32 << position;
        }
    }
    neighbours
}

pub(super) fn neighbourhood(mask: &[u8], index: usize, stride: [usize; 3]) -> u32 {
    let mut neighbours = 0u32;
    for (position, offset) in OFFSET.iter().enumerate() {
        let neighbour = offset[0] * stride[0] as isize
            + offset[1] * stride[1] as isize
            + offset[2] * stride[2] as isize;
        let target = (index as isize + neighbour) as usize;
        if mask[target] != 0 {
            neighbours |= 1u32 << position;
        }
    }
    neighbours
}

pub(super) fn simple(mask: &[u8], index: usize, stride: [usize; 3]) -> bool {
    let neighbours = neighbourhood(mask, index, stride);
    neighbours.count_ones() >= 2
        && components(neighbours) == 1
        && keeps_background(mask, index, neighbours, stride)
}

pub(super) fn keeps_background(
    mask: &[u8],
    index: usize,
    neighbours: u32,
    stride: [usize; 3],
) -> bool {
    let mut cavity = 0u32;
    for (position, offset) in OFFSET.iter().enumerate() {
        if neighbours & (1 << position) != 0 {
            continue;
        }
        let target = (index as isize
            + offset[0] * stride[0] as isize
            + offset[1] * stride[1] as isize
            + offset[2] * stride[2] as isize) as usize;
        if mask[target] == 0 {
            cavity |= 1 << position;
        }
    }
    six_components(cavity) <= 1
}
