use super::{
    CategoryPlot, Distribution, DistributionGroup, DistributionSeries, Histogram, Plot, Scatter,
    Trend,
};
use crate::csv::line;

const PRECISION: usize = 6;

fn number(value: f32) -> String {
    if value.is_finite() {
        format!("{value:.PRECISION$}")
    } else {
        String::new()
    }
}

fn real(value: f64) -> String {
    if value.is_finite() {
        format!("{value:.PRECISION$}")
    } else {
        String::new()
    }
}

impl Plot {
    pub fn csv(&self) -> String {
        match self {
            Self::Histogram(histogram) => histogram_csv(histogram),
            Self::Categories(categories) => categories_csv(categories),
            Self::Scatter(scatter) => scatter_csv(scatter),
            Self::Distribution(distribution) => distribution_csv(distribution),
            Self::Trend(trend) => trend_csv(trend),
            Self::Ripley(ripley) => ripley.table(),
            Self::NearestNeighbour(nearest) => nearest.table(),
            Self::Enrichment(enrichment) => enrichment.table(),
        }
    }
}

fn histogram_csv(histogram: &Histogram) -> String {
    let mut text = line(&["bin_start", "bin_end", "total", "gated"]);
    for bin in 0..histogram.bins() {
        let (start, end) = histogram.bin_range(bin);
        let total = histogram.total(bin).to_string();
        let gated = histogram.gated(bin).to_string();
        text.push_str(&line(&[&number(start), &number(end), &total, &gated]));
    }
    text
}

fn categories_csv(categories: &CategoryPlot) -> String {
    let mut text = line(&["code", "category", "total", "gated"]);
    for (index, label) in categories.categories().labels().iter().enumerate() {
        let code = index.to_string();
        let total = categories.count(index).to_string();
        let gated = categories.gated(index).to_string();
        text.push_str(&line(&[&code, label, &total, &gated]));
    }
    text
}

fn scatter_csv(scatter: &Scatter) -> String {
    let mut text = line(&[
        "x_bin", "x_label", "x_start", "x_end", "y_bin", "y_label", "y_start", "y_end", "total",
        "gated",
    ]);
    let x_labels = scatter.x_categories().map(|categories| categories.labels());
    let y_labels = scatter.y_categories().map(|categories| categories.labels());
    let x_step = (scatter.x_high() - scatter.x_low()) / scatter.x_bins() as f32;
    let y_step = (scatter.y_high() - scatter.y_low()) / scatter.y_bins() as f32;
    for row in 0..scatter.y_bins() {
        for column in 0..scatter.x_bins() {
            let total = scatter.total_at(column, row);
            let gated = scatter.gated_at(column, row);
            if total == 0 && gated == 0 {
                continue;
            }
            let x_index = column.to_string();
            let y_index = row.to_string();
            let x_label = x_labels
                .and_then(|labels| labels.get(column))
                .map_or("", String::as_str);
            let y_label = y_labels
                .and_then(|labels| labels.get(row))
                .map_or("", String::as_str);
            let x_start = number(scatter.x_low() + x_step * column as f32);
            let x_end = number(scatter.x_low() + x_step * (column + 1) as f32);
            let y_start = number(scatter.y_low() + y_step * row as f32);
            let y_end = number(scatter.y_low() + y_step * (row + 1) as f32);
            let total = total.to_string();
            let gated = gated.to_string();
            text.push_str(&line(&[
                &x_index, x_label, &x_start, &x_end, &y_index, y_label, &y_start, &y_end, &total,
                &gated,
            ]));
        }
    }
    text
}

fn distribution_csv(distribution: &Distribution) -> String {
    let mut text = line(&[
        "group",
        "frame",
        "series",
        "count",
        "minimum",
        "lower_quartile",
        "median",
        "upper_quartile",
        "mean",
        "deviation",
        "whisker_low",
        "whisker_high",
    ]);
    for group in distribution.groups() {
        push_distribution_group(&mut text, group, "total", group.total());
        if let Some(gated) = group.gated() {
            push_distribution_group(&mut text, group, "gated", gated);
        }
    }
    text
}

fn push_distribution_group(
    text: &mut String,
    group: &DistributionGroup,
    series: &str,
    values: &DistributionSeries,
) {
    let frame = group
        .time()
        .map_or_else(String::new, |time| time.to_string());
    let count = values.count().to_string();
    let minimum = real(values.minimum());
    let lower = real(values.lower_quartile());
    let median = real(values.median());
    let upper = real(values.upper_quartile());
    let mean = real(values.mean());
    let deviation = real(values.deviation());
    let whisker_low = real(values.whisker_low());
    let whisker_high = real(values.whisker_high());
    text.push_str(&line(&[
        group.label(),
        &frame,
        series,
        &count,
        &minimum,
        &lower,
        &median,
        &upper,
        &mean,
        &deviation,
        &whisker_low,
        &whisker_high,
    ]));
}

fn trend_csv(trend: &Trend) -> String {
    let mut text = line(&["frame", "count", "value", "deviation", "lower", "upper"]);
    for point in trend.points() {
        let frame = point.time().to_string();
        let count = point.count().to_string();
        let value = number(point.value());
        let deviation = point.deviation().map_or_else(String::new, number);
        let lower = number(point.lower());
        let upper = number(point.upper());
        text.push_str(&line(&[&frame, &count, &value, &deviation, &lower, &upper]));
    }
    text
}
