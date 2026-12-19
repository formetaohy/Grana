use std::sync::Arc;

use grana_chart::{Chart, DistributionStyle, Gates, Heading, Page, describe};
use grana_i18n::Language;
use grana_measure::{Filter, Plot, Table};
use grana_session::SessionView;

use crate::state::Workspace;

pub(crate) use grana_report::{
    Request as ComparisonRequest, chart as comparison_chart, group_names, set_names,
};

pub fn page(
    view: &SessionView<'_>,
    distribution: DistributionStyle,
    language: Language,
) -> Option<Page> {
    plot_page(view, distribution, language).map(|chart| Page::Plot(Box::new(chart)))
}

pub fn distance_profile_page(
    view: &SessionView<'_>,
    set: grana_scene::ObjectSetId,
    language: Language,
) -> Option<Page> {
    crate::distance::page(view.scene?, set, language)
}

pub fn comparison_page(view: &SessionView<'_>, workspace: &Workspace) -> Option<Page> {
    let metrics = view.batch.as_ref().map_or(&[][..], |batch| batch.metrics);
    let rows = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.comparison);
    let tests = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.significance);
    let interactions = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.interactions);
    let index = workspace
        .comparison_metric
        .as_ref()
        .and_then(|key| metrics.iter().position(|metric| metric.key() == key))
        .unwrap_or(0);
    let metric = metrics.get(index)?;
    comparison_chart(ComparisonRequest {
        rows,
        tests,
        interactions,
        metric,
        index,
        axis: workspace.comparison_axis,
        group: workspace.comparison_group.as_deref(),
        key: workspace.comparison_key.as_deref(),
        style: workspace.distribution_style,
        language: workspace.language,
    })
    .map(|built| built.page)
}

pub fn figure_chart(
    view: &SessionView<'_>,
    workspace: &Workspace,
    kind: &grana_board::PanelKind,
) -> Option<Page> {
    match kind {
        grana_board::PanelKind::Plot => {
            page(view, workspace.distribution_style, workspace.language)
        }
        grana_board::PanelKind::Comparison {
            metric,
            axis,
            group,
            key,
        } => {
            let metrics = view.batch.as_ref().map_or(&[][..], |batch| batch.metrics);
            let rows = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.comparison);
            let tests = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.significance);
            let interactions = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.interactions);
            let index = match metric.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => metrics.iter().position(|metric| metric.key() == name)?,
                None => 0,
            };
            let metric = metrics.get(index)?;
            let axis = match axis {
                grana_board::Axis::Conditions => grana_report::Axis::Conditions,
                grana_board::Axis::Frames => grana_report::Axis::Frames,
            };
            comparison_chart(ComparisonRequest {
                rows,
                tests,
                interactions,
                metric,
                index,
                axis,
                group: group.as_deref().filter(|name| !name.is_empty()),
                key: key.as_deref().filter(|name| !name.is_empty()),
                style: workspace.distribution_style,
                language: workspace.language,
            })
            .map(|built| built.page)
        }
        grana_board::PanelKind::View { .. } | grana_board::PanelKind::Note { .. } => None,
    }
}

fn plot_page(
    view: &SessionView<'_>,
    distribution: DistributionStyle,
    language: Language,
) -> Option<Chart> {
    let measure = view.measure;
    let table = measure.table()?;
    let plot = measure.plot()?.clone();
    let target = measure
        .target()
        .and_then(|id| view.scene.and_then(|scene| scene.objects.get(id)))
        .map(|set| set.name().to_string());
    let description = describe::plot(language, &plot, table, target.as_deref());
    let gate = match &plot {
        Plot::Histogram(histogram) => Gates {
            x: range(measure.filters(), histogram.column()),
            y: None,
            ..Gates::default()
        },
        Plot::Categories(categories) => Gates {
            x_categories: category_flags(table, measure.filters(), categories.column()),
            ..Gates::default()
        },
        Plot::Scatter(scatter) => Gates {
            x: range(measure.filters(), scatter.x()),
            y: range(measure.filters(), scatter.y()),
            x_categories: category_flags(table, measure.filters(), scatter.x()),
            y_categories: category_flags(table, measure.filters(), scatter.y()),
        },
        Plot::Distribution(distribution) => Gates {
            x: range(measure.filters(), distribution.column()),
            y: None,
            ..Gates::default()
        },
        Plot::Trend(trend) => Gates {
            y: range(measure.filters(), trend.column()),
            ..Gates::default()
        },
        Plot::Ripley(_) | Plot::NearestNeighbour(_) => Gates::default(),
        Plot::Enrichment(_) => Gates::default(),
    };
    Some(Chart {
        heading: Heading::new(description.title, description.y, description.x)
            .with_summary(description.summary)
            .with_empty(description.empty)
            .with_language(language),
        plot,
        gate,
        highlight: None,
        distribution,
    })
}

fn range(filters: &[Filter], column: usize) -> Option<(f32, f32)> {
    filters
        .iter()
        .find(|filter| filter.column() == column)
        .and_then(|filter| filter.range())
        .map(|(minimum, maximum)| (minimum as f32, maximum as f32))
}

pub(crate) fn category_flags(
    table: &Table,
    filters: &[Filter],
    column: usize,
) -> Option<Arc<[bool]>> {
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
