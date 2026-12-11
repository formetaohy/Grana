use std::collections::VecDeque;

use crate::Error;

const MIN_OVERLAP: i64 = 16;
const MIN_AGREEMENT: f32 = 0.4;
const RELAXATIONS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Right,
    Below,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offset {
    pub x: i64,
    pub y: i64,
}

impl Offset {
    pub fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub first: usize,
    pub second: usize,
    pub offset: Offset,
}

impl Edge {
    pub fn new(first: usize, second: usize, offset: Offset) -> Self {
        Self {
            first,
            second,
            offset,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Plane {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Plane {
    pub fn new(width: usize, height: usize, values: Vec<f32>) -> Self {
        assert!(
            width > 0 && height > 0,
            "a registration plane covers at least one pixel"
        );
        assert_eq!(
            values.len(),
            width * height,
            "a registration plane holds one value per pixel"
        );
        Self {
            width,
            height,
            values,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn values(&self) -> &[f32] {
        &self.values
    }
}

struct Integral {
    width: usize,
    sum: Vec<f64>,
    square: Vec<f64>,
}

impl Integral {
    fn new(plane: &Plane) -> Self {
        let width = plane.width + 1;
        let height = plane.height + 1;
        let mut sum = vec![0.0f64; width * height];
        let mut square = vec![0.0f64; width * height];
        for y in 0..plane.height {
            let mut row_sum = 0.0f64;
            let mut row_square = 0.0f64;
            for x in 0..plane.width {
                let value = f64::from(plane.values[x + plane.width * y]);
                let value = if value.is_finite() { value } else { 0.0 };
                row_sum += value;
                row_square += value * value;
                let slot = (x + 1) + width * (y + 1);
                sum[slot] = sum[x + 1 + width * y] + row_sum;
                square[slot] = square[x + 1 + width * y] + row_square;
            }
        }
        Self { width, sum, square }
    }

    fn rect(&self, x0: usize, x1: usize, y0: usize, y1: usize) -> (f64, f64) {
        let at = |table: &[f64]| {
            table[x1 + self.width * y1] - table[x0 + self.width * y1] - table[x1 + self.width * y0]
                + table[x0 + self.width * y0]
        };
        (at(&self.sum), at(&self.square))
    }
}

fn transform(
    values: &mut [rustfft::num_complex::Complex<f64>],
    across: usize,
    down: usize,
    inverse: bool,
    planner: &mut rustfft::FftPlanner<f64>,
) {
    let row_fft = if inverse {
        planner.plan_fft_inverse(across)
    } else {
        planner.plan_fft_forward(across)
    };
    for row in 0..down {
        row_fft.process(&mut values[row * across..(row + 1) * across]);
    }
    let column_fft = if inverse {
        planner.plan_fft_inverse(down)
    } else {
        planner.plan_fft_forward(down)
    };
    let mut line = vec![rustfft::num_complex::Complex::default(); down];
    for column in 0..across {
        for (slot, value) in line.iter_mut().enumerate() {
            *value = values[column + across * slot];
        }
        column_fft.process(&mut line);
        for (slot, value) in line.iter().enumerate() {
            values[column + across * slot] = *value;
        }
    }
    if inverse {
        let scale = 1.0 / (across * down) as f64;
        for value in values.iter_mut() {
            *value *= scale;
        }
    }
}

fn correlate(first: &Plane, second: &Plane) -> Vec<f64> {
    let across = (2 * first.width - 1).next_power_of_two();
    let down = (2 * first.height - 1).next_power_of_two();
    let fill = |plane: &Plane| {
        let mut spectrum = vec![rustfft::num_complex::Complex::default(); across * down];
        for y in 0..plane.height {
            for x in 0..plane.width {
                let value = f64::from(plane.values[x + plane.width * y]);
                spectrum[x + across * y] = rustfft::num_complex::Complex::new(
                    if value.is_finite() { value } else { 0.0 },
                    0.0,
                );
            }
        }
        spectrum
    };
    let mut planner = rustfft::FftPlanner::new();
    let mut left = fill(first);
    let mut right = fill(second);
    transform(&mut left, across, down, false, &mut planner);
    transform(&mut right, across, down, false, &mut planner);
    for (held, other) in left.iter_mut().zip(&right) {
        *held *= other.conj();
    }
    transform(&mut left, across, down, true, &mut planner);
    left.into_iter().map(|value| value.re).collect()
}

pub fn estimate(first: &Plane, second: &Plane, side: Side) -> Result<Offset, Error> {
    if (first.width, first.height) != (second.width, second.height) {
        return Err(Error::new(
            "the tiles of a mosaic share the extent of their registration plane",
        ));
    }
    let bounds = search_bounds(first.width, first.height, side, MIN_OVERLAP);
    if bounds.x.is_empty() || bounds.y.is_empty() {
        return Err(Error::new("the tiles share no overlapping region"));
    }
    let first_integral = Integral::new(first);
    let second_integral = Integral::new(second);
    let cross = correlate(first, second);
    let across = (2 * first.width - 1).next_power_of_two();
    let down = (2 * first.height - 1).next_power_of_two();
    let mut best: Option<(Offset, f32)> = None;
    for y in bounds.y {
        for x in bounds.x.clone() {
            let offset = Offset::new(x, y);
            let Some(score) = normalized(
                first,
                &first_integral,
                &second_integral,
                &cross,
                across,
                down,
                offset,
            ) else {
                continue;
            };
            if best.is_none_or(|(_, current)| score > current) {
                best = Some((offset, score));
            }
        }
    }
    match best {
        Some((offset, score)) if score >= MIN_AGREEMENT => Ok(offset),
        Some((_, score)) => Err(Error::new(format!(
            "the tiles overlap by too little structure to register (correlation {score:.2})"
        ))),
        None => Err(Error::new("the tiles share no overlapping region")),
    }
}

#[derive(Clone, Debug)]
struct Bounds {
    x: std::ops::RangeInclusive<i64>,
    y: std::ops::RangeInclusive<i64>,
}

fn search_bounds(width: usize, height: usize, side: Side, overlap: i64) -> Bounds {
    let (width, height) = (width as i64, height as i64);
    match side {
        Side::Right => Bounds {
            x: 1..=width - overlap,
            y: -(height - overlap)..=height - overlap,
        },
        Side::Below => Bounds {
            x: -(width - overlap)..=width - overlap,
            y: 1..=height - overlap,
        },
    }
}

fn normalized(
    first: &Plane,
    first_integral: &Integral,
    second_integral: &Integral,
    cross: &[f64],
    across: usize,
    down: usize,
    offset: Offset,
) -> Option<f32> {
    let width = first.width as i64;
    let height = first.height as i64;
    let x_start = offset.x.max(0);
    let x_end = (width + offset.x).min(width);
    let y_start = offset.y.max(0);
    let y_end = (height + offset.y).min(height);
    if x_end - x_start < MIN_OVERLAP || y_end - y_start < MIN_OVERLAP {
        return None;
    }
    let count = ((x_end - x_start) * (y_end - y_start)) as f64;
    let (left, left_square) = first_integral.rect(
        x_start as usize,
        x_end as usize,
        y_start as usize,
        y_end as usize,
    );
    let (right, right_square) = second_integral.rect(
        (x_start - offset.x) as usize,
        (x_end - offset.x) as usize,
        (y_start - offset.y) as usize,
        (y_end - offset.y) as usize,
    );
    let lag_x = offset.x.rem_euclid(across as i64) as usize;
    let lag_y = offset.y.rem_euclid(down as i64) as usize;
    let product = cross[lag_x + across * lag_y];
    let covariance = product - left * right / count;
    let variance = (left_square - left * left / count).max(0.0)
        * (right_square - right * right / count).max(0.0);
    let scale = variance.sqrt();
    (scale > 0.0 && scale.is_finite() && covariance.is_finite())
        .then(|| (covariance / scale) as f32)
}

pub fn solve(count: usize, edges: &[Edge]) -> Result<Vec<Offset>, Error> {
    assert!(count > 0, "a mosaic holds at least one tile");
    let mut adjacency = vec![Vec::new(); count];
    for (index, edge) in edges.iter().enumerate() {
        assert!(
            edge.first < count && edge.second < count && edge.first != edge.second,
            "a mosaic edge joins two distinct tiles"
        );
        adjacency[edge.first].push((edge.second, index, true));
        adjacency[edge.second].push((edge.first, index, false));
    }
    let mut positions = vec![Offset::default(); count];
    let mut seen = vec![false; count];
    seen[0] = true;
    let mut queue = VecDeque::from([0usize]);
    while let Some(tile) = queue.pop_front() {
        for (neighbour, index, forward) in &adjacency[tile] {
            if seen[*neighbour] {
                continue;
            }
            let offset = edges[*index].offset;
            let shift = if *forward {
                offset
            } else {
                Offset::new(-offset.x, -offset.y)
            };
            positions[*neighbour] =
                Offset::new(positions[tile].x + shift.x, positions[tile].y + shift.y);
            seen[*neighbour] = true;
            queue.push_back(*neighbour);
        }
    }
    if seen.iter().any(|seen| !seen) {
        return Err(Error::new("the tile grid is not connected"));
    }
    let mut x = positions
        .iter()
        .map(|offset| offset.x as f64)
        .collect::<Vec<_>>();
    let mut y = positions
        .iter()
        .map(|offset| offset.y as f64)
        .collect::<Vec<_>>();
    for _ in 0..RELAXATIONS {
        for edge in edges {
            relax(&mut x, edge.first, edge.second, edge.offset.x as f64);
            relax(&mut y, edge.first, edge.second, edge.offset.y as f64);
        }
    }
    Ok(x.iter()
        .zip(&y)
        .map(|(x, y)| Offset::new(x.round() as i64, y.round() as i64))
        .collect())
}

fn relax(values: &mut [f64], first: usize, second: usize, offset: f64) {
    let error = values[second] - values[first] - offset;
    if first == 0 {
        values[second] -= error;
    } else if second == 0 {
        values[first] += error;
    } else {
        values[first] += 0.5 * error;
        values[second] -= 0.5 * error;
    }
}
