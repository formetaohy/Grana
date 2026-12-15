use grana_chart::{Chart, DistributionStyle, Gates, Heading, Page, describe};
use grana_i18n::Language;
use grana_measure::Plot;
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
        },
        Plot::Scatter(scatter) => Gates {
            x: range(measure.filters(), scatter.x()),
            y: range(measure.filters(), scatter.y()),
        },
        Plot::Distribution(distribution) => Gates {
            x: range(measure.filters(), distribution.column()),
            y: None,
        },
        Plot::Trend(trend) => Gates {
            x: None,
            y: range(measure.filters(), trend.column()),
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

fn range(filters: &[grana_measure::Filter], column: usize) -> Option<(f32, f32)> {
    filters
        .iter()
        .find(|filter| filter.column() == column)
        .map(|filter| (filter.minimum() as f32, filter.maximum() as f32))
}
