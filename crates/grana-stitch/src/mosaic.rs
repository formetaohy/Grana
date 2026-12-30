use std::ops::RangeInclusive;

use crate::Error;

const MIN_OVERLAP: i64 = 16;
const MIN_OVERLAP_FRACTION: f64 = 0.03;
const MAX_PERPENDICULAR_SHIFT: f64 = 0.2;
const MAX_OVERLAP_FRACTION: f64 = 1.0;
const COARSE_STEP: i64 = 3;
const FINE_RADIUS: i64 = 4;
const REGULARIZATION: f64 = 0.01;
const PCG_ITERATIONS: usize = 2000;
const CONFIDENCE_RATIO: f64 = 0.7;
const CONFIDENCE_FLOOR: f64 = 0.15;
const CONFIDENCE_CEILING: f64 = 0.75;
const PARALLEL_SPREAD: f64 = 6.0;
const PARALLEL_FRACTION: f64 = 0.03;
const PERPENDICULAR_SPREAD: f64 = 4.0;
const TOLERANCE_FLOOR: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Right,
    Below,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Offset {
    pub x: f64,
    pub y: f64,
}

impl Offset {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pair {
    pub(crate) offset: Offset,
    pub(crate) score: f64,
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

struct Bounds {
    x: RangeInclusive<i64>,
    y: RangeInclusive<i64>,
}

pub struct Overlap {
    first: usize,
    second: usize,
    side: Side,
    width: i64,
    height: i64,
    bounds: Bounds,
    first_integral: Integral,
    second_integral: Integral,
    cross: Vec<f64>,
    across: usize,
    down: usize,
}

impl Overlap {
    pub fn new(
        first: usize,
        second: usize,
        side: Side,
        first_plane: &Plane,
        second_plane: &Plane,
    ) -> Result<Self, Error> {
        if (first_plane.width, first_plane.height) != (second_plane.width, second_plane.height) {
            return Err(Error::new(
                "the tiles of a mosaic share the extent of their registration plane",
            ));
        }
        let width = first_plane.width as i64;
        let height = first_plane.height as i64;
        let bounds = search_bounds(width, height, side);
        if bounds.x.is_empty() || bounds.y.is_empty() {
            return Err(Error::new("the tiles share no overlapping region"));
        }
        Ok(Self {
            first,
            second,
            side,
            width,
            height,
            bounds,
            first_integral: Integral::new(first_plane),
            second_integral: Integral::new(second_plane),
            cross: correlate(first_plane, second_plane),
            across: (2 * first_plane.width - 1).next_power_of_two(),
            down: (2 * first_plane.height - 1).next_power_of_two(),
        })
    }

    fn score(&self, x: i64, y: i64) -> Option<f64> {
        normalized(
            self.width,
            self.height,
            &self.first_integral,
            &self.second_integral,
            &self.cross,
            self.across,
            self.down,
            x,
            y,
        )
    }

    fn subpixel(&self, x: i64, y: i64) -> Pair {
        let center = self.score(x, y).unwrap_or(0.0);
        let shift = |low: Option<f64>, high: Option<f64>| {
            let (Some(low), Some(high)) = (low, high) else {
                return 0.0;
            };
            let denominator = low - 2.0 * center + high;
            if denominator >= 0.0 || denominator.abs() < 1.0e-12 {
                return 0.0;
            }
            (0.5 * (low - high) / denominator).clamp(-0.5, 0.5)
        };
        let dx = shift(self.score(x - 1, y), self.score(x + 1, y));
        let dy = shift(self.score(x, y - 1), self.score(x, y + 1));
        Pair {
            offset: Offset::new(x as f64 + dx, y as f64 + dy),
            score: center,
        }
    }

    fn local_window(&self, cx: i64, cy: i64, half: i64, penalty: f64) -> Pair {
        let mut best: Option<(i64, i64, f64)> = None;
        let mut best_objective = f64::NEG_INFINITY;
        for y in (cy - half)..=(cy + half) {
            for x in (cx - half)..=(cx + half) {
                let Some(score) = self.score(x, y) else {
                    continue;
                };
                let dx = x as f64 - cx as f64;
                let dy = y as f64 - cy as f64;
                let objective = score - penalty * (dx * dx + dy * dy);
                if objective > best_objective {
                    best_objective = objective;
                    best = Some((x, y, score));
                }
            }
        }
        match best {
            Some((x, y, _)) => self.subpixel(x, y),
            None => Pair {
                offset: Offset::new(cx as f64, cy as f64),
                score: 0.0,
            },
        }
    }

    pub(crate) fn broad(&self) -> Pair {
        let mut best: Option<(i64, i64, f64)> = None;
        for y in (*self.bounds.y.start()..=*self.bounds.y.end()).step_by(COARSE_STEP as usize) {
            for x in (*self.bounds.x.start()..=*self.bounds.x.end()).step_by(COARSE_STEP as usize) {
                let Some(score) = self.score(x, y) else {
                    continue;
                };
                if best.is_none_or(|(_, _, current)| score > current) {
                    best = Some((x, y, score));
                }
            }
        }
        match best {
            Some((x, y, _)) => self.local_window(x, y, FINE_RADIUS + COARSE_STEP, 0.0),
            None => Pair {
                offset: Offset::new(
                    (*self.bounds.x.start() + *self.bounds.x.end()) as f64 * 0.5,
                    (*self.bounds.y.start() + *self.bounds.y.end()) as f64 * 0.5,
                ),
                score: 0.0,
            },
        }
    }
}

pub(crate) fn parallel_map<T, R, F>(items: &[T], work: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let workers = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .clamp(1, 16)
        .min(items.len().max(1));
    let chunk = items.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for slice in items.chunks(chunk) {
            let work = &work;
            handles.push(scope.spawn(move || slice.iter().map(work).collect::<Vec<R>>()));
        }
        let mut out = Vec::with_capacity(items.len());
        for handle in handles {
            out.extend(
                handle
                    .join()
                    .expect("a registration worker finishes without panicking"),
            );
        }
        out
    })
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
    thread_local! {
        static PLANNER: std::cell::RefCell<rustfft::FftPlanner<f64>> =
            std::cell::RefCell::new(rustfft::FftPlanner::new());
    }
    let mut left = fill(first);
    let mut right = fill(second);
    PLANNER.with(|planner| {
        let mut planner = planner.borrow_mut();
        transform(&mut left, across, down, false, &mut planner);
        transform(&mut right, across, down, false, &mut planner);
    });
    for (held, other) in left.iter_mut().zip(&right) {
        *held *= other.conj();
    }
    PLANNER.with(|planner| {
        let mut planner = planner.borrow_mut();
        transform(&mut left, across, down, true, &mut planner);
    });
    left.into_iter().map(|value| value.re).collect()
}

fn search_bounds(width: i64, height: i64, side: Side) -> Bounds {
    let (overlap_x, overlap_y) = (
        (width as f64 * MIN_OVERLAP_FRACTION) as i64,
        (height as f64 * MIN_OVERLAP_FRACTION) as i64,
    );
    let overlap_x = overlap_x.max(MIN_OVERLAP).min(width / 2);
    let overlap_y = overlap_y.max(MIN_OVERLAP).min(height / 2);
    let max_overlap_x = ((1.0 - MAX_OVERLAP_FRACTION) * width as f64) as i64;
    let max_overlap_y = ((1.0 - MAX_OVERLAP_FRACTION) * height as f64) as i64;
    let margin_y = (MAX_PERPENDICULAR_SHIFT * height as f64) as i64;
    let margin_x = (MAX_PERPENDICULAR_SHIFT * width as f64) as i64;
    match side {
        Side::Right => Bounds {
            x: max_overlap_x..=width - overlap_x,
            y: -margin_y..=margin_y,
        },
        Side::Below => Bounds {
            x: -margin_x..=margin_x,
            y: max_overlap_y..=height - overlap_y,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn normalized(
    width: i64,
    height: i64,
    first_integral: &Integral,
    second_integral: &Integral,
    cross: &[f64],
    across: usize,
    down: usize,
    offset_x: i64,
    offset_y: i64,
) -> Option<f64> {
    let x_start = offset_x.max(0);
    let x_end = (width + offset_x).min(width);
    let y_start = offset_y.max(0);
    let y_end = (height + offset_y).min(height);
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
        (x_start - offset_x) as usize,
        (x_end - offset_x) as usize,
        (y_start - offset_y) as usize,
        (y_end - offset_y) as usize,
    );
    let lag_x = offset_x.rem_euclid(across as i64) as usize;
    let lag_y = offset_y.rem_euclid(down as i64) as usize;
    let product = cross[lag_x + across * lag_y];
    let covariance = product - left * right / count;
    let variance = (left_square - left * left / count).max(0.0)
        * (right_square - right * right / count).max(0.0);
    let scale = variance.sqrt();
    (scale > 0.0 && scale.is_finite() && covariance.is_finite()).then(|| covariance / scale)
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        0.5 * (values[middle - 1] + values[middle])
    } else {
        values[middle]
    }
}

fn median_value(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    median(&mut sorted)
}

fn spread(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let center = median_value(values);
    let residuals = values
        .iter()
        .map(|value| (value - center).abs())
        .collect::<Vec<_>>();
    1.4826 * median_value(&residuals)
}

fn boundary_model(
    rows: usize,
    columns: usize,
    overlaps: &[Overlap],
    broad: &[Pair],
    trusted: &mut [bool],
    side: Side,
) -> Vec<Offset> {
    let boundaries = match side {
        Side::Right => columns - 1,
        Side::Below => rows - 1,
    };
    if boundaries == 0 {
        return Vec::new();
    }
    let entries = overlaps
        .iter()
        .enumerate()
        .filter(|(_, overlap)| overlap.side == side)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return vec![Offset::default(); boundaries];
    }
    let best = entries
        .iter()
        .map(|&index| broad[index].score)
        .filter(|score| score.is_finite())
        .fold(f64::NEG_INFINITY, f64::max);
    let floor = match best > 0.0 {
        true => (CONFIDENCE_RATIO * best).clamp(CONFIDENCE_FLOOR, CONFIDENCE_CEILING),
        false => 0.0,
    };
    let mut candidates = entries
        .iter()
        .copied()
        .filter(|&index| broad[index].score >= floor)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        candidates = entries;
    }
    let component = |index: usize, parallel: bool| match (side, parallel) {
        (Side::Right, true) | (Side::Below, false) => broad[index].offset.x,
        (Side::Right, false) | (Side::Below, true) => broad[index].offset.y,
    };
    let parallel_values = candidates
        .iter()
        .map(|&index| component(index, true))
        .collect::<Vec<_>>();
    let perpendicular_values = candidates
        .iter()
        .map(|&index| component(index, false))
        .collect::<Vec<_>>();
    let center_parallel = median_value(&parallel_values);
    let center_perpendicular = median_value(&perpendicular_values);
    let parallel_tolerance = (PARALLEL_SPREAD * spread(&parallel_values))
        .max(PARALLEL_FRACTION * center_parallel.abs())
        .max(TOLERANCE_FLOOR);
    let perpendicular_tolerance =
        (PERPENDICULAR_SPREAD * spread(&perpendicular_values)).max(TOLERANCE_FLOOR);
    let selected = candidates
        .iter()
        .copied()
        .filter(|&index| {
            (component(index, true) - center_parallel).abs() <= parallel_tolerance
                && (component(index, false) - center_perpendicular).abs() <= perpendicular_tolerance
        })
        .collect::<Vec<_>>();
    let selected = match selected.is_empty() {
        true => candidates,
        false => selected,
    };
    for &index in &selected {
        trusted[index] = true;
    }
    let fallback = match side {
        Side::Right => Offset::new(center_parallel, center_perpendicular),
        Side::Below => Offset::new(center_perpendicular, center_parallel),
    };
    (0..boundaries)
        .map(|boundary| {
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            for &index in &selected {
                let overlap = &overlaps[index];
                let matches = match side {
                    Side::Right => {
                        overlap.first % columns == boundary && overlap.second == overlap.first + 1
                    }
                    Side::Below => {
                        overlap.first / columns == boundary
                            && overlap.second == overlap.first + columns
                    }
                };
                if matches {
                    xs.push(broad[index].offset.x);
                    ys.push(broad[index].offset.y);
                }
            }
            match xs.is_empty() {
                true => fallback,
                false => Offset::new(median_value(&xs), median_value(&ys)),
            }
        })
        .collect()
}

fn nominal_grid(rows: usize, columns: usize, right: &[Offset], below: &[Offset]) -> Vec<Offset> {
    let mut column_prefix = vec![Offset::default(); columns];
    for column in 1..columns {
        let step = right[column - 1];
        column_prefix[column] = Offset::new(
            column_prefix[column - 1].x + step.x,
            column_prefix[column - 1].y + step.y,
        );
    }
    let mut row_prefix = vec![Offset::default(); rows];
    for row in 1..rows {
        let step = below[row - 1];
        row_prefix[row] = Offset::new(
            row_prefix[row - 1].x + step.x,
            row_prefix[row - 1].y + step.y,
        );
    }
    let mut nominal = vec![Offset::default(); rows * columns];
    for row in 0..rows {
        for column in 0..columns {
            nominal[row * columns + column] = Offset::new(
                column_prefix[column].x + row_prefix[row].x,
                column_prefix[column].y + row_prefix[row].y,
            );
        }
    }
    nominal
}

struct Constraint {
    first: usize,
    second: usize,
    target: Offset,
    weight: f64,
}

fn solve_positions(count: usize, constraints: &[Constraint], initial: &[Offset]) -> Vec<Offset> {
    let size = count * 2;
    let mut diagonal = vec![0.0f64; size];
    let mut rhs = vec![0.0f64; size];
    for constraint in constraints {
        let f = 2 * constraint.first;
        let s = 2 * constraint.second;
        diagonal[f] += constraint.weight;
        diagonal[f + 1] += constraint.weight;
        diagonal[s] += constraint.weight;
        diagonal[s + 1] += constraint.weight;
        rhs[s] += constraint.weight * constraint.target.x;
        rhs[s + 1] += constraint.weight * constraint.target.y;
        rhs[f] -= constraint.weight * constraint.target.x;
        rhs[f + 1] -= constraint.weight * constraint.target.y;
    }
    for value in &mut diagonal[..2] {
        *value = 1.0;
    }
    for value in &mut rhs[..2] {
        *value = 0.0;
    }
    for value in diagonal.iter_mut().skip(2) {
        *value = value.max(1.0e-12);
    }
    let apply = |input: &[f64], output: &mut [f64]| {
        output.fill(0.0);
        for constraint in constraints {
            let f = 2 * constraint.first;
            let s = 2 * constraint.second;
            let dx = input[s] - input[f];
            let dy = input[s + 1] - input[f + 1];
            output[s] += constraint.weight * dx;
            output[s + 1] += constraint.weight * dy;
            output[f] -= constraint.weight * dx;
            output[f + 1] -= constraint.weight * dy;
        }
        output[0] = 0.0;
        output[1] = 0.0;
    };
    let mut x = Vec::with_capacity(size);
    for offset in initial {
        x.push(offset.x);
        x.push(offset.y);
    }
    x[0] = 0.0;
    x[1] = 0.0;
    let mut ax = vec![0.0f64; size];
    apply(&x, &mut ax);
    let mut r = rhs
        .iter()
        .zip(&ax)
        .map(|(b, ax)| b - ax)
        .collect::<Vec<_>>();
    r[0] = 0.0;
    r[1] = 0.0;
    let norm_rhs = rhs
        .iter()
        .map(|value| value * value)
        .sum::<f64>()
        .sqrt()
        .max(1.0);
    let mut z = r
        .iter()
        .zip(&diagonal)
        .map(|(r, d)| r / d)
        .collect::<Vec<_>>();
    let mut p = z.clone();
    let mut rz = r.iter().zip(&z).map(|(r, z)| r * z).sum::<f64>();
    for _ in 0..PCG_ITERATIONS {
        apply(&p, &mut ax);
        let denominator = p.iter().zip(&ax).map(|(p, a)| p * a).sum::<f64>();
        if denominator <= 0.0 || !denominator.is_finite() {
            break;
        }
        let alpha = rz / denominator;
        for (x_value, step_value) in x.iter_mut().zip(&p) {
            *x_value += alpha * step_value;
        }
        for (r_value, ax_value) in r.iter_mut().zip(&ax) {
            *r_value -= alpha * ax_value;
        }
        let residual = r.iter().map(|value| value * value).sum::<f64>().sqrt();
        if residual <= 1.0e-10 * norm_rhs {
            break;
        }
        for (z_value, (r_value, d_value)) in z.iter_mut().zip(r.iter().zip(&diagonal)) {
            *z_value = r_value / d_value;
        }
        let next = r.iter().zip(&z).map(|(r, z)| r * z).sum::<f64>();
        let beta = next / rz;
        for (p_value, z_value) in p.iter_mut().zip(&z) {
            *p_value = z_value + beta * *p_value;
        }
        rz = next;
    }
    (0..count)
        .map(|index| Offset::new(x[2 * index], x[2 * index + 1]))
        .collect()
}

pub fn solve(rows: usize, columns: usize, overlaps: &[Overlap]) -> Result<Vec<Offset>, Error> {
    let count = rows
        .checked_mul(columns)
        .filter(|count| *count > 0)
        .ok_or_else(|| Error::new("a tile grid holds at least one tile"))?;
    if overlaps.is_empty() {
        return Err(Error::new("the tile grid holds no neighbor overlaps"));
    }
    for overlap in overlaps {
        if overlap.first >= count || overlap.second >= count || overlap.first == overlap.second {
            return Err(Error::new("a tile overlap joins two distinct grid tiles"));
        }
    }
    let mut adjacency = vec![Vec::new(); count];
    for overlap in overlaps {
        adjacency[overlap.first].push(overlap.second);
        adjacency[overlap.second].push(overlap.first);
    }
    let mut seen = vec![false; count];
    seen[0] = true;
    let mut queue = vec![0usize];
    while let Some(tile) = queue.pop() {
        for &next in &adjacency[tile] {
            if !seen[next] {
                seen[next] = true;
                queue.push(next);
            }
        }
    }
    if seen.iter().any(|seen| !seen) {
        return Err(Error::new("the tile grid is not connected"));
    }

    let broad = parallel_map(overlaps, Overlap::broad);
    let mut trusted = vec![false; overlaps.len()];
    let right = boundary_model(rows, columns, overlaps, &broad, &mut trusted, Side::Right);
    let below = boundary_model(rows, columns, overlaps, &broad, &mut trusted, Side::Below);
    let nominal = nominal_grid(rows, columns, &right, &below);
    let mut constraints = Vec::with_capacity(overlaps.len() + 2 * count);
    for (index, overlap) in overlaps.iter().enumerate() {
        if !trusted[index] {
            continue;
        }
        let weight = broad[index].score.clamp(0.0, 1.0).powi(2);
        if weight <= 0.0 {
            continue;
        }
        constraints.push(Constraint {
            first: overlap.first,
            second: overlap.second,
            target: broad[index].offset,
            weight,
        });
    }
    for row in 0..rows {
        for column in 0..columns {
            let tile = row * columns + column;
            if column + 1 < columns {
                constraints.push(spring(tile, tile + 1, &nominal));
            }
            if row + 1 < rows {
                constraints.push(spring(tile, tile + columns, &nominal));
            }
        }
    }
    Ok(solve_positions(count, &constraints, &nominal))
}

fn spring(first: usize, second: usize, nominal: &[Offset]) -> Constraint {
    Constraint {
        first,
        second,
        target: Offset::new(
            nominal[second].x - nominal[first].x,
            nominal[second].y - nominal[first].y,
        ),
        weight: REGULARIZATION,
    }
}
