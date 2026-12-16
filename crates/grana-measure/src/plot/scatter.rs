use super::bins;
use super::category::Categories;
use super::extent;
use super::summary::{Moments, Summary};
use crate::correlation::Pearson;
use crate::mask::Mask;
use crate::measured::Measured;
use crate::table::Table;

#[derive(Clone, Debug, PartialEq)]
pub struct Scatter {
    x: usize,
    y: usize,
    x_low: f32,
    x_high: f32,
    y_low: f32,
    y_high: f32,
    x_bins: usize,
    y_bins: usize,
    x_categories: Option<Categories>,
    y_categories: Option<Categories>,
    total: Vec<u64>,
    gated: Vec<u64>,
    peak: u64,
    x_summary: Summary,
    y_summary: Summary,
    correlation: Option<f64>,
}

impl Scatter {
    pub fn x(&self) -> usize {
        self.x
    }

    pub fn y(&self) -> usize {
        self.y
    }

    pub fn x_low(&self) -> f32 {
        self.x_low
    }

    pub fn x_high(&self) -> f32 {
        self.x_high
    }

    pub fn y_low(&self) -> f32 {
        self.y_low
    }

    pub fn y_high(&self) -> f32 {
        self.y_high
    }

    pub fn x_bins(&self) -> usize {
        self.x_bins
    }

    pub fn y_bins(&self) -> usize {
        self.y_bins
    }

    pub fn x_categories(&self) -> Option<&Categories> {
        self.x_categories.as_ref()
    }

    pub fn y_categories(&self) -> Option<&Categories> {
        self.y_categories.as_ref()
    }

    pub fn total_at(&self, column: usize, row: usize) -> u64 {
        self.total[row * self.x_bins + column]
    }

    pub fn gated_at(&self, column: usize, row: usize) -> u64 {
        self.gated[row * self.x_bins + column]
    }

    pub fn peak(&self) -> u64 {
        self.peak
    }

    pub fn x_summary(&self) -> Summary {
        self.x_summary
    }

    pub fn correlation(&self) -> Option<f64> {
        self.correlation
    }
}

#[derive(Clone, Copy)]
struct Grid {
    x_low: f32,
    x_high: f32,
    y_low: f32,
    y_high: f32,
    x_bins: usize,
    y_bins: usize,
}

impl Grid {
    fn of(table: &Table, x: usize, y: usize) -> Self {
        let x_categories = Categories::of(table, x);
        let y_categories = Categories::of(table, y);
        let (x_low, x_high) = match &x_categories {
            Some(categories) => (categories.low(), categories.high()),
            None => extent(table, x),
        };
        let (y_low, y_high) = match &y_categories {
            Some(categories) => (categories.low(), categories.high()),
            None => extent(table, y),
        };
        let x_bins = match &x_categories {
            Some(categories) => categories.len(),
            None => bins::scatter(table, x, x_high - x_low),
        };
        let y_bins = match &y_categories {
            Some(categories) => categories.len(),
            None => bins::scatter(table, y, y_high - y_low),
        };
        Self {
            x_low,
            x_high,
            y_low,
            y_high,
            x_bins,
            y_bins,
        }
    }

    fn cell(self, values: (&[Measured], &[Measured]), row: usize) -> Option<usize> {
        let column = bins::index(values.0[row], self.x_low, self.x_high, self.x_bins)?;
        let line = bins::index(values.1[row], self.y_low, self.y_high, self.y_bins)?;
        Some(line * self.x_bins + column)
    }
}

impl Table {
    pub(crate) fn scatter(&self, x: usize, y: usize, gated: &Mask) -> Scatter {
        let x_categories = Categories::of(self, x);
        let y_categories = Categories::of(self, y);
        let grid = Grid::of(self, x, y);
        let xs = self.materialize(x);
        let ys = self.materialize(y);
        let values = (xs.as_slice(), ys.as_slice());
        let mut total = vec![0u64; grid.x_bins * grid.y_bins];
        for row in 0..self.rows() {
            if let Some(index) = grid.cell(values, row) {
                total[index] += 1;
            }
        }
        let mut counts = vec![0u64; grid.x_bins * grid.y_bins];
        let mut x_moments = Moments::new();
        let mut y_moments = Moments::new();
        let mut correlation = Pearson::default();
        let correlated = x_categories.is_none() && y_categories.is_none();
        for row in gated.iter() {
            let first = xs[row];
            let second = ys[row];
            if let Some(index) = grid.cell(values, row) {
                counts[index] += 1;
            }
            x_moments.push(first);
            y_moments.push(second);
            if correlated && let (Some(first), Some(second)) = (first.present(), second.present()) {
                correlation.push(first, second);
            }
        }
        let peak = total.iter().copied().max().unwrap_or(0);
        Scatter {
            x,
            y,
            x_low: grid.x_low,
            x_high: grid.x_high,
            y_low: grid.y_low,
            y_high: grid.y_high,
            x_bins: grid.x_bins,
            y_bins: grid.y_bins,
            x_categories,
            y_categories,
            total,
            gated: counts,
            peak,
            x_summary: x_moments.summary(),
            y_summary: y_moments.summary(),
            correlation: correlation.value(),
        }
    }
}
