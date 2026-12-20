use grana_measure::copy as measure;
use grana_measure::{
    Column, Distribution, Enrichment, Histogram, MeasureView, NearestNeighbour, Plot, Population,
    Ripley, Scatter, Table, Trend, Unit,
};

pub struct Description {
    pub title: String,
    pub y: String,
    pub x: String,
    pub summary: String,
    pub empty: &'static str,
}

pub fn column(column: &Column) -> String {
    let raw = measure::column(column.label());
    let mut chars = raw.chars();
    let label = match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    };
    let unit = column.unit().suffix();
    if unit.is_empty() {
        label
    } else {
        format!("{label} ({unit})")
    }
}

pub fn plot(plot: &Plot, table: &Table, target: Option<&str>) -> Description {
    let columns = table.columns();
    let unit = Unit::length(table.space()).suffix();
    let (title, y, x) = match plot {
        Plot::Histogram(histogram) => (
            measure::histogram_title(&column(&columns[histogram.column()])),
            measure::y_objects().to_string(),
            format!("X: {}", column(&columns[histogram.column()])),
        ),
        Plot::Categories(categories) => {
            let name = column(&columns[categories.column()]);
            let title = match categories.view() {
                MeasureView::Distribution => measure::distribution_title(&name),
                _ => measure::histogram_title(&name),
            };
            (
                title,
                measure::y_objects().to_string(),
                format!("X: {name}"),
            )
        }
        Plot::Scatter(scatter) => (
            measure::scatter_title(
                &column(&columns[scatter.y()]),
                &column(&columns[scatter.x()]),
            ),
            format!("Y: {}", column(&columns[scatter.y()])),
            format!("X: {}", column(&columns[scatter.x()])),
        ),
        Plot::Distribution(distribution) => (
            measure::distribution_title(&column(&columns[distribution.column()])),
            format!("Y: {}", column(&columns[distribution.column()])),
            measure::x_groups().to_string(),
        ),
        Plot::Trend(trend) => (
            measure::trend_title(&column(&columns[trend.column()])),
            format!("Y: {}", column(&columns[trend.column()])),
            measure::x_frame().to_string(),
        ),
        Plot::Ripley(_) => (
            measure::ripley_title().to_string(),
            measure::y_ripley(unit),
            measure::x_radius(unit),
        ),
        Plot::NearestNeighbour(_) => (
            measure::nearest_title().to_string(),
            measure::y_nearest().to_string(),
            measure::x_radius(unit),
        ),
        Plot::Enrichment(_) => (
            measure::enrichment_title().to_string(),
            measure::y_index_class().to_string(),
            measure::x_neighbour_class().to_string(),
        ),
    };
    Description {
        title,
        y,
        x,
        summary: caption(plot, table, target),
        empty: empty(plot),
    }
}

pub fn empty(plot: &Plot) -> &'static str {
    match plot {
        Plot::Histogram(_) | Plot::Categories(_) | Plot::Scatter(_) | Plot::Distribution(_) => {
            measure::no_objects()
        }
        Plot::Trend(_) => measure::no_frames_trend(),
        Plot::Ripley(_) | Plot::NearestNeighbour(_) => measure::no_spatial(),
        Plot::Enrichment(_) => measure::no_classes(),
    }
}

fn trend_unit(population: Population) -> Option<&'static str> {
    match population {
        Population::Object => Some(measure::unit_objects()),
        Population::Track => Some(measure::unit_tracks()),
        Population::Molecule => Some(measure::unit_molecules()),
        Population::Frame => None,
    }
}

pub fn caption(plot: &Plot, table: &Table, target: Option<&str>) -> String {
    let total = table.rows() as u64;
    match plot {
        Plot::Histogram(histogram) => histogram_summary(histogram, table, total),
        Plot::Categories(categories) => {
            let count = measure::comparison_summary(categories.categories().len());
            if categories.gated_total() < categories.total() {
                format!(
                    "{count} · {}",
                    measure::gated_objects(categories.gated_total(), categories.total())
                )
            } else {
                format!("{count} · {}", measure::objects(categories.total()))
            }
        }
        Plot::Scatter(scatter) => scatter_summary(scatter, total),
        Plot::Distribution(distribution) => distribution_summary(distribution),
        Plot::Trend(trend) => {
            if trend.points().is_empty() {
                measure::no_frames_trend().to_string()
            } else if trend.gated() < trend.total() {
                measure::gated_values_over_frames(trend.gated(), trend.total(), trend.frames())
            } else {
                measure::values_over_frames(trend.total(), trend.frames())
            }
        }
        Plot::Ripley(ripley) => ripley_caption(ripley, target),
        Plot::NearestNeighbour(nearest) => nearest_caption(nearest, target),
        Plot::Enrichment(enrichment) => enrichment_caption(enrichment, table.space()),
    }
}

pub fn histogram_summary(histogram: &Histogram, table: &Table, total: u64) -> String {
    let statistics = histogram.summary();
    let column = &table.columns()[histogram.column()];
    let places = column.decimals() as usize;
    let unit = column.unit().suffix();
    if statistics.count() == 0 {
        format!("{} · {}", measure::objects(total), measure::ungated())
    } else {
        let median = grana_measure::number(statistics.median(), places);
        let mad = grana_measure::number(statistics.mad(), places);
        let low = grana_measure::number(statistics.lower_quartile(), places);
        let high = grana_measure::number(statistics.upper_quartile(), places);
        let mean = grana_measure::number(statistics.mean(), places);
        let deviation = grana_measure::number(statistics.deviation(), places);
        format!(
            "{} · {} · MAD {mad} · IQR {low}–{high} · {} · σ {deviation}",
            measure::gated_count(statistics.count(), total),
            measure::median(&median, unit),
            measure::mean(&mean, unit)
        )
    }
}

pub fn scatter_summary(scatter: &Scatter, total: u64) -> String {
    let correlation = scatter
        .correlation()
        .map_or_else(|| "r —".to_string(), |value| format!("r = {value:.3}"));
    if scatter.x_summary().count() == 0 {
        format!("{} · {}", measure::objects(total), measure::ungated())
    } else {
        format!(
            "{} · {correlation}",
            measure::gated_count(scatter.x_summary().count(), total)
        )
    }
}

pub fn distribution_summary(distribution: &Distribution) -> String {
    let groups = measure::groups(distribution.groups().len());
    if distribution.gated() < distribution.total() {
        format!(
            "{groups} · {}",
            measure::gated_objects(distribution.gated(), distribution.total())
        )
    } else {
        format!("{groups} · {}", measure::objects(distribution.total()))
    }
}

pub fn ripley_caption(ripley: &Ripley, target: Option<&str>) -> String {
    let census = ripley.census();
    let mut summary = spatial_summary(census, target);
    if census.single() > 0 {
        summary = format!("{summary} · {}", measure::ripley_single(census.single()));
    }
    match ripley.test() {
        Some(test) => format!(
            "{summary} · {}",
            measure::ripley_test(&format!("= {:.3}", test.p()), test.beyond())
        ),
        None => summary,
    }
}

pub fn nearest_caption(nearest: &NearestNeighbour, target: Option<&str>) -> String {
    let census = nearest.census();
    let summary = spatial_summary(census, target);
    let outside = nearest
        .points()
        .iter()
        .filter(|point| point.beyond())
        .count();
    if outside > 0 {
        format!("{summary} · {outside} {}", measure::ripley_outside())
    } else {
        summary
    }
}

pub fn enrichment_caption(enrichment: &Enrichment, space: grana_volume::Space) -> String {
    let summary = measure::enrichment_summary(
        enrichment.classes().len(),
        &format!(
            "{:.2} {}",
            enrichment.radius(),
            Unit::length(space).suffix()
        ),
        enrichment.permutations(),
    );
    let significant = enrichment.significant();
    if significant == 0 {
        summary
    } else {
        format!(
            "{summary} · {}",
            measure::enrichment_significant(significant)
        )
    }
}

fn spatial_summary(census: grana_measure::Census, target: Option<&str>) -> String {
    match target {
        Some(name) if census.partners() > 0 => {
            measure::paired_summary(census.valid(), census.objects(), census.partners(), name)
        }
        _ => measure::ripley_summary(census.valid(), census.objects()),
    }
}

pub fn trend_caption(trend: &Trend) -> String {
    if trend.points().is_empty() {
        return measure::no_frames_trend().to_string();
    }
    let (gated, total, frames) = (trend.gated(), trend.total(), trend.frames());
    match (trend_unit(trend.population()), gated < total) {
        (Some(unit), true) => measure::gated_trend_caption(unit, gated, total, frames),
        (Some(unit), false) => measure::trend_caption(unit, total, frames),
        (None, true) => measure::gated_values_over_frames(gated, total, frames),
        (None, false) => measure::values_over_frames(total, frames),
    }
}
