use std::sync::Arc;

use grana_i18n::Language;
use grana_measure::{Filter, Plot, Table};

use crate::{Chart, DistributionStyle, Gates, Heading, Page, describe};

pub fn chart(
    plot: &Plot,
    table: &Table,
    filters: &[Filter],
    target: Option<&str>,
    distribution: DistributionStyle,
    language: Language,
) -> Chart {
    let description = describe::plot(language, plot, table, target);
    let gate = match plot {
        Plot::Histogram(histogram) => Gates {
            x: range(filters, histogram.column()),
            y: None,
            ..Gates::default()
        },
        Plot::Categories(categories) => Gates {
            x_categories: category_flags(table, filters, categories.column()),
            ..Gates::default()
        },
        Plot::Scatter(scatter) => Gates {
            x: range(filters, scatter.x()),
            y: range(filters, scatter.y()),
            x_categories: category_flags(table, filters, scatter.x()),
            y_categories: category_flags(table, filters, scatter.y()),
        },
        Plot::Distribution(distribution) => Gates {
            x: range(filters, distribution.column()),
            y: None,
            ..Gates::default()
        },
        Plot::Trend(trend) => Gates {
            y: range(filters, trend.column()),
            ..Gates::default()
        },
        Plot::Ripley(_) | Plot::NearestNeighbour(_) | Plot::Enrichment(_) => Gates::default(),
    };
    Chart {
        heading: Heading::new(description.title, description.y, description.x)
            .with_summary(description.summary)
            .with_empty(description.empty)
            .with_language(language),
        plot: plot.clone(),
        gate,
        highlight: None,
        distribution,
    }
}

pub fn page(
    plot: &Plot,
    table: &Table,
    filters: &[Filter],
    target: Option<&str>,
    distribution: DistributionStyle,
    language: Language,
) -> Page {
    Page::Plot(Box::new(chart(
        plot,
        table,
        filters,
        target,
        distribution,
        language,
    )))
}

pub fn range(filters: &[Filter], column: usize) -> Option<(f32, f32)> {
    filters
        .iter()
        .find(|filter| filter.column() == column)
        .and_then(|filter| filter.range())
        .map(|(minimum, maximum)| (minimum as f32, maximum as f32))
}

pub fn category_flags(table: &Table, filters: &[Filter], column: usize) -> Option<Arc<[bool]>> {
    let count = table.columns().get(column)?.categories()?.len();
    let filter = filters.iter().find(|filter| filter.column() == column)?;
    let selected = filter.codes()?;
    Some(
        (0..count)
            .map(|code| selected.binary_search(&(code as u32)).is_ok())
            .collect::<Vec<_>>()
            .into(),
    )
}
