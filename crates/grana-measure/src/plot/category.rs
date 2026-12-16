use std::sync::Arc;

use crate::mask::Mask;
use crate::measured::Measured;
use crate::table::Table;

use super::MeasureView;

#[derive(Clone, Debug, PartialEq)]
pub struct Categories {
    labels: Arc<[String]>,
}

impl Categories {
    pub fn new(labels: Vec<String>) -> Self {
        assert!(
            !labels.is_empty(),
            "a categorical axis names at least one category"
        );
        Self {
            labels: labels.into(),
        }
    }

    pub fn of(table: &Table, column: usize) -> Option<Self> {
        let categories = table.columns().get(column)?.categories()?;
        Some(Self::new(categories.to_vec()))
    }

    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    pub fn len(&self) -> usize {
        self.labels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    pub fn label(&self, index: usize) -> Option<&str> {
        self.labels.get(index).map(String::as_str)
    }

    pub(crate) fn low(&self) -> f32 {
        -0.5
    }

    pub(crate) fn high(&self) -> f32 {
        self.len() as f32 - 0.5
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CategoryPlot {
    column: usize,
    view: MeasureView,
    categories: Categories,
    total: Vec<u64>,
    gated: Vec<u64>,
    total_count: u64,
    gated_count: u64,
}

impl CategoryPlot {
    pub fn column(&self) -> usize {
        self.column
    }

    pub fn view(&self) -> MeasureView {
        self.view
    }

    pub fn categories(&self) -> &Categories {
        &self.categories
    }

    pub fn category(&self, index: usize) -> Option<&str> {
        self.categories.label(index)
    }

    pub fn count(&self, index: usize) -> u64 {
        self.total.get(index).copied().unwrap_or(0)
    }

    pub fn gated(&self, index: usize) -> u64 {
        self.gated.get(index).copied().unwrap_or(0)
    }

    pub fn total(&self) -> u64 {
        self.total_count
    }

    pub fn gated_total(&self) -> u64 {
        self.gated_count
    }

    pub fn peak(&self) -> u64 {
        self.total.iter().copied().max().unwrap_or(0)
    }
}

pub(crate) fn category_code(value: Measured, count: usize) -> Option<usize> {
    let code = value.present()?;
    if !code.is_finite() || code < 0.0 || code.fract() != 0.0 || code > f64::from(u32::MAX) {
        return None;
    }
    let code = code as usize;
    (code < count).then_some(code)
}

impl Table {
    pub(crate) fn category_plot(
        &self,
        column: usize,
        view: MeasureView,
        gated: &Mask,
    ) -> Option<CategoryPlot> {
        let categories = Categories::of(self, column)?;
        let count = categories.len();
        let values = self.materialize(column);
        let mut total = vec![0u64; count];
        let mut total_count = 0u64;
        for value in values.iter() {
            if let Some(code) = category_code(*value, count) {
                total[code] += 1;
                total_count += 1;
            }
        }
        let mut gated_counts = vec![0u64; count];
        let mut gated_count = 0u64;
        for row in gated.iter() {
            if let Some(code) = category_code(values[row], count) {
                gated_counts[code] += 1;
                gated_count += 1;
            }
        }
        Some(CategoryPlot {
            column,
            view,
            categories,
            total,
            gated: gated_counts,
            total_count,
            gated_count,
        })
    }
}
