use grana_i18n::{Language, measure};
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

pub fn column(language: Language, column: &Column) -> String {
    let raw = measure::column(language, column.label());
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

pub fn plot(language: Language, plot: &Plot, table: &Table, target: Option<&str>) -> Description {
    let columns = table.columns();
    let unit = Unit::length(table.space()).suffix();
    let (title, y, x) = match plot {
        Plot::Histogram(histogram) => (
            measure::histogram_title(language, &column(language, &columns[histogram.column()])),
            measure::y_objects(language).to_string(),
            format!("X: {}", column(language, &columns[histogram.column()])),
        ),
        Plot::Categories(categories) => {
            let name = column(language, &columns[categories.column()]);
            let title = match categories.view() {
                MeasureView::Distribution => measure::distribution_title(language, &name),
                _ => measure::histogram_title(language, &name),
            };
            (
                title,
                measure::y_objects(language).to_string(),
                format!("X: {name}"),
            )
        }
        Plot::Scatter(scatter) => (
            measure::scatter_title(
                language,
                &column(language, &columns[scatter.y()]),
                &column(language, &columns[scatter.x()]),
            ),
            format!("Y: {}", column(language, &columns[scatter.y()])),
            format!("X: {}", column(language, &columns[scatter.x()])),
        ),
        Plot::Distribution(distribution) => (
            measure::distribution_title(
                language,
                &column(language, &columns[distribution.column()]),
            ),
            format!("Y: {}", column(language, &columns[distribution.column()])),
            measure::x_groups(language).to_string(),
        ),
        Plot::Trend(trend) => (
            measure::trend_title(language, &column(language, &columns[trend.column()])),
            format!("Y: {}", column(language, &columns[trend.column()])),
            measure::x_frame(language).to_string(),
        ),
        Plot::Ripley(_) => (
            measure::ripley_title(language).to_string(),
            measure::y_ripley(language, unit),
            measure::x_radius(language, unit),
        ),
        Plot::NearestNeighbour(_) => (
            measure::nearest_title(language).to_string(),
            measure::y_nearest(language).to_string(),
            measure::x_radius(language, unit),
        ),
        Plot::Enrichment(_) => (
            measure::enrichment_title(language).to_string(),
            measure::y_index_class(language).to_string(),
            measure::x_neighbour_class(language).to_string(),
        ),
    };
    Description {
        title,
        y,
        x,
        summary: caption(plot, table, language, target),
        empty: empty(language, plot),
    }
}

pub fn empty(language: Language, plot: &Plot) -> &'static str {
    match plot {
        Plot::Histogram(_) | Plot::Categories(_) | Plot::Scatter(_) | Plot::Distribution(_) => {
            measure::no_objects(language)
        }
        Plot::Trend(_) => measure::no_frames_trend(language),
        Plot::Ripley(_) | Plot::NearestNeighbour(_) => measure::no_spatial(language),
        Plot::Enrichment(_) => measure::no_classes(language),
    }
}

fn trend_unit(language: Language, population: Population) -> Option<&'static str> {
    match population {
        Population::Object => Some(measure::unit_objects(language)),
        Population::Track => Some(measure::unit_tracks(language)),
        Population::Molecule => Some(measure::unit_molecules(language)),
        Population::Frame => None,
    }
}

pub fn caption(plot: &Plot, table: &Table, language: Language, target: Option<&str>) -> String {
    let total = table.rows() as u64;
    match plot {
        Plot::Histogram(histogram) => histogram_summary(histogram, table, total, language),
        Plot::Categories(categories) => {
            let count = measure::comparison_summary(language, categories.categories().len());
            if categories.gated_total() < categories.total() {
                format!(
                    "{count} · {}",
                    measure::gated_objects(language, categories.gated_total(), categories.total())
                )
            } else {
                format!(
                    "{count} · {}",
                    measure::objects(language, categories.total())
                )
            }
        }
        Plot::Scatter(scatter) => scatter_summary(scatter, total, language),
        Plot::Distribution(distribution) => distribution_summary(distribution, language),
        Plot::Trend(trend) => {
            if trend.points().is_empty() {
                measure::no_frames_trend(language).to_string()
            } else if trend.gated() < trend.total() {
                measure::gated_values_over_frames(
                    language,
                    trend.gated(),
                    trend.total(),
                    trend.frames(),
                )
            } else {
                measure::values_over_frames(language, trend.total(), trend.frames())
            }
        }
        Plot::Ripley(ripley) => ripley_caption(language, ripley, target),
        Plot::NearestNeighbour(nearest) => nearest_caption(language, nearest, target),
        Plot::Enrichment(enrichment) => enrichment_caption(language, enrichment, table.space()),
    }
}

pub fn histogram_summary(
    histogram: &Histogram,
    table: &Table,
    total: u64,
    language: Language,
) -> String {
    let statistics = histogram.summary();
    let column = &table.columns()[histogram.column()];
    let places = column.decimals() as usize;
    let unit = column.unit().suffix();
    if statistics.count() == 0 {
        format!(
            "{} · {}",
            measure::objects(language, total),
            measure::ungated(language)
        )
    } else {
        let median = grana_measure::number(statistics.median(), places);
        let mad = grana_measure::number(statistics.mad(), places);
        let low = grana_measure::number(statistics.lower_quartile(), places);
        let high = grana_measure::number(statistics.upper_quartile(), places);
        let mean = grana_measure::number(statistics.mean(), places);
        let deviation = grana_measure::number(statistics.deviation(), places);
        format!(
            "{} · {} · MAD {mad} · IQR {low}–{high} · {} · σ {deviation}",
            measure::gated_count(language, statistics.count(), total),
            measure::median(language, &median, unit),
            measure::mean(language, &mean, unit)
        )
    }
}

pub fn scatter_summary(scatter: &Scatter, total: u64, language: Language) -> String {
    let correlation = scatter
        .correlation()
        .map_or_else(|| "r —".to_string(), |value| format!("r = {value:.3}"));
    if scatter.x_summary().count() == 0 {
        format!(
            "{} · {}",
            measure::objects(language, total),
            measure::ungated(language)
        )
    } else {
        format!(
            "{} · {correlation}",
            measure::gated_count(language, scatter.x_summary().count(), total)
        )
    }
}

pub fn distribution_summary(distribution: &Distribution, language: Language) -> String {
    let groups = measure::groups(language, distribution.groups().len());
    if distribution.gated() < distribution.total() {
        format!(
            "{groups} · {}",
            measure::gated_objects(language, distribution.gated(), distribution.total())
        )
    } else {
        format!(
            "{groups} · {}",
            measure::objects(language, distribution.total())
        )
    }
}

pub fn ripley_caption(language: Language, ripley: &Ripley, target: Option<&str>) -> String {
    let census = ripley.census();
    let mut summary = spatial_summary(language, census, target);
    if census.single() > 0 {
        summary = format!(
            "{summary} · {}",
            measure::ripley_single(language, census.single())
        );
    }
    match ripley.test() {
        Some(test) => format!(
            "{summary} · {}",
            measure::ripley_test(language, &format!("= {:.3}", test.p()), test.beyond())
        ),
        None => summary,
    }
}

pub fn nearest_caption(
    language: Language,
    nearest: &NearestNeighbour,
    target: Option<&str>,
) -> String {
    let census = nearest.census();
    let summary = spatial_summary(language, census, target);
    let outside = nearest
        .points()
        .iter()
        .filter(|point| point.beyond())
        .count();
    if outside > 0 {
        format!(
            "{summary} · {outside} {}",
            measure::ripley_outside(language)
        )
    } else {
        summary
    }
}

pub fn enrichment_caption(
    language: Language,
    enrichment: &Enrichment,
    space: grana_volume::Space,
) -> String {
    let summary = measure::enrichment_summary(
        language,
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
            measure::enrichment_significant(language, significant)
        )
    }
}

fn spatial_summary(
    language: Language,
    census: grana_measure::Census,
    target: Option<&str>,
) -> String {
    match target {
        Some(name) if census.partners() > 0 => measure::paired_summary(
            language,
            census.valid(),
            census.objects(),
            census.partners(),
            name,
        ),
        _ => measure::ripley_summary(language, census.valid(), census.objects()),
    }
}

pub fn trend_caption(language: Language, trend: &Trend) -> String {
    if trend.points().is_empty() {
        return measure::no_frames_trend(language).to_string();
    }
    let (gated, total, frames) = (trend.gated(), trend.total(), trend.frames());
    match (trend_unit(language, trend.population()), gated < total) {
        (Some(unit), true) => measure::gated_trend_caption(language, unit, gated, total, frames),
        (Some(unit), false) => measure::trend_caption(language, unit, total, frames),
        (None, true) => measure::gated_values_over_frames(language, gated, total, frames),
        (None, false) => measure::values_over_frames(language, total, frames),
    }
}
