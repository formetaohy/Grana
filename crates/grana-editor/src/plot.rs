use glam::Vec2;
use grana_chart::{
    Axis, Brush, BrushKind, Decor, Gates, Heading, Highlight, Style, View as ChartView, describe,
};
use grana_i18n::Language;
use grana_measure::{
    CategoryPlot, Distribution, Enrichment, Filter, Histogram, Lasso, MeasureView, Measured,
    NearestNeighbour, Observation, Plot, Ripley, Scatter, Table, Trend,
};
use grana_scene::{Item, Measure, ObjectSetId, Selection};
use grana_session::Command;
use grana_ui::{BuildContext, Cursor, Element, Key, Length, Phase, Rect, Role, State};

use crate::message::{Message, PlotEvent};
use crate::state::{PlotDrag, View, Workspace};

const POINT_LIMIT: u64 = 4096;
const BRUSH_SLOP: f32 = 0.005;
const LASSO_STEP: f32 = 0.002;
const HOVER_REACH: f32 = 11.0;

enum Readout {
    None,
    Bin {
        low: f32,
        high: f32,
        total: u64,
        gated: u64,
    },
    Cell {
        x: f32,
        y: f32,
        observation: Option<Observation>,
    },
    Group(usize),
    Frame {
        time: u32,
        point: Option<usize>,
    },
    Radius {
        radius: f32,
        point: Option<usize>,
    },
    Enrichment(usize),
    Category(usize),
}

struct PlotView<'a> {
    plot: &'a Plot,
    table: &'a Table,
    rows: &'a [u32],
    filters: &'a [Filter],
    lasso: Option<&'a Lasso>,
    selection: Option<usize>,
    pointer: Vec2,
    hovering: bool,
    origin: Option<Vec2>,
    vertices: &'a [Vec2],
    gate: Option<BrushKind>,
    moved: bool,
}

impl PlotView<'_> {
    fn decor(&self) -> Decor<'_> {
        Decor {
            gates: self.gates(),
            highlight: self.highlight(),
            pointer: self.hovering.then_some(self.pointer),
            lasso: self.lasso,
            brush: self.brush(),
            sparse: self.rows.len() as u64 <= POINT_LIMIT,
        }
    }

    fn gates(&self) -> Gates {
        match self.plot {
            Plot::Histogram(histogram) => Gates {
                x: range(self.filters, histogram.column()),
                ..Gates::default()
            },
            Plot::Categories(categories) => Gates {
                x_categories: crate::chart::category_flags(
                    self.table,
                    self.filters,
                    categories.column(),
                ),
                ..Gates::default()
            },
            Plot::Scatter(scatter) => Gates {
                x: range(self.filters, scatter.x()),
                y: range(self.filters, scatter.y()),
                x_categories: crate::chart::category_flags(self.table, self.filters, scatter.x()),
                y_categories: crate::chart::category_flags(self.table, self.filters, scatter.y()),
            },
            Plot::Distribution(distribution) => Gates {
                x: range(self.filters, distribution.column()),
                ..Gates::default()
            },
            Plot::Trend(trend) => Gates {
                y: range(self.filters, trend.column()),
                ..Gates::default()
            },
            Plot::Ripley(_) | Plot::NearestNeighbour(_) => Gates::default(),
            Plot::Enrichment(_) => Gates::default(),
        }
    }

    fn highlight(&self) -> Option<Highlight> {
        let row = self.selection?;
        match self.plot {
            Plot::Histogram(histogram) => Some(Highlight::Value(
                self.table
                    .cached_value(row, histogram.column())?
                    .present()? as f32,
            )),
            Plot::Categories(categories) => {
                let code = self
                    .table
                    .cached_value(row, categories.column())?
                    .present()?;
                if !code.is_finite()
                    || code < 0.0
                    || code.fract() != 0.0
                    || code > f64::from(u32::MAX)
                {
                    return None;
                }
                let index = code as usize;
                (index < categories.categories().len())
                    .then_some(Highlight::Group { index, value: 0.0 })
            }
            Plot::Scatter(scatter) => Some(Highlight::Point(Vec2::new(
                self.table.cached_value(row, scatter.x())?.present()? as f32,
                self.table.cached_value(row, scatter.y())?.present()? as f32,
            ))),
            Plot::Distribution(distribution) => {
                let observation = self.table.observation(row);
                let value = self
                    .table
                    .cached_value(row, distribution.column())?
                    .present()?;
                group_index(distribution, observation).map(|index| Highlight::Group {
                    index,
                    value: value as f32,
                })
            }
            Plot::Trend(trend) => {
                let time = self.table.observation(row).time()?;
                Some(Highlight::Point(Vec2::new(
                    time as f32 + 1.0,
                    self.table.cached_value(row, trend.column())?.present()? as f32,
                )))
            }
            Plot::Ripley(_) | Plot::NearestNeighbour(_) | Plot::Enrichment(_) => None,
        }
    }

    fn brush(&self) -> Option<Brush<'_>> {
        if !self.moved {
            return None;
        }
        let from = self.origin?;
        Some(Brush {
            kind: self.gate?,
            from,
            to: self.pointer,
            points: self.vertices,
        })
    }
}

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Vec<Element<'a, Message>> {
    let measure = state.measure;
    let (Some(table), Some(plot)) = (measure.table(), measure.plot()) else {
        return Vec::new();
    };
    let language = ctx.language();
    let theme = *ctx.theme();
    let distribution = state.workspace.distribution_style;
    let style = Style::card(&theme, distribution).with_language(language);
    let frame = style.metrics.frame(rect);
    if rect.width() < 140.0 || rect.height() < 80.0 {
        return Vec::new();
    }
    let pointer = ctx.pointer();
    let drag = &state.workspace.drag;
    let active = drag.view == Some(plot.view()) && drag.moved && drag.origin.is_some();
    let hovering = frame.contains(pointer) && !active;
    let readout = match plot {
        Plot::Histogram(histogram) if hovering => histogram_readout(histogram, frame, pointer),
        Plot::Categories(categories) if hovering => category_readout(categories, frame, pointer),
        Plot::Scatter(scatter) if hovering => {
            scatter_readout(scatter, table, measure, frame, pointer)
        }
        Plot::Distribution(distribution) if hovering => {
            distribution_readout(distribution, frame, pointer)
        }
        Plot::Trend(trend) if hovering => trend_readout(trend, frame, pointer),
        Plot::Ripley(ripley) if hovering => ripley_readout(ripley, frame, pointer),
        Plot::NearestNeighbour(nearest) if hovering => nearest_readout(nearest, frame, pointer),
        Plot::Enrichment(enrichment) if hovering => enrichment_readout(enrichment, frame, pointer),
        Plot::Histogram(_)
        | Plot::Categories(_)
        | Plot::Scatter(_)
        | Plot::Distribution(_)
        | Plot::Trend(_)
        | Plot::Ripley(_)
        | Plot::NearestNeighbour(_)
        | Plot::Enrichment(_) => Readout::None,
    };
    let target = measure
        .target()
        .and_then(|id| state.scene.objects.get(id))
        .map(|set| set.name().to_string());
    let description = describe::plot(language, plot, table, target.as_deref());
    let heading = Heading::new("", description.y, description.x)
        .with_summary(summary_text(
            plot,
            table,
            readout,
            language,
            &description.summary,
        ))
        .with_empty(description.empty);
    let selection = state.scene.selection().map(|selection| {
        let item = match selection.item {
            Item::Object(id) => u64::from(id.raw()) * 2,
            Item::Track(id) => u64::from(id.raw()) * 2 + 1,
        };
        (selection.set.raw(), item)
    });
    let scene = state.scene;
    let rows = measure.rows();
    let filters = measure.filters();
    let lasso = measure.lasso();
    let selected = measure.selected_row(scene);
    let vertices = drag.vertices.as_slice();
    let origin = drag.origin.filter(|_| drag.view == Some(plot.view()));
    let gate = drag.gate;
    let moved = drag.moved;
    let props = (
        measure.state_hash(),
        measure
            .set()
            .and_then(|set| state.scene.objects.get(set))
            .map_or(0, |set| set.revision().raw()),
        table.rows(),
        rows.len(),
        (selection, scene.time()),
        matches!(
            state.workspace.distribution_style,
            grana_chart::DistributionStyle::Violin
        ),
        hovering.then(|| (pointer.x.to_bits(), pointer.y.to_bits())),
        origin.map(|point| (point.x.to_bits(), point.y.to_bits())),
        gate.map_or(0u8, |kind| match kind {
            BrushKind::Rectangle => 1,
            BrushKind::Lasso => 2,
        }),
        moved,
        vertices.len(),
        vertices.iter().fold(0u64, |hash, point| {
            hash.rotate_left(7)
                ^ u64::from(point.x.to_bits())
                ^ (u64::from(point.y.to_bits()) << 32)
        }),
    );
    let canvas = grana_ui::canvas(Length::Fill, rect.height())
        .view(props, move |_, painter, info| {
            let card = info.rect;
            let surface = theme.surface(Role::Card, State::Rest);
            painter.outlined(card, surface.corners, surface.fill, surface.border);
            let style = Style::card(&theme, distribution).with_language(language);
            let chart = PlotView {
                plot,
                table,
                rows,
                filters,
                lasso,
                selection: selected.map(|row| row as usize),
                pointer,
                hovering,
                origin,
                vertices,
                gate,
                moved,
            };
            let view = ChartView {
                heading: &heading,
                plot: chart.plot,
                style,
                decor: chart.decor(),
            };
            view.paint(painter, card);
        })
        .at(rect)
        .key(Key::new("plot.surface"))
        .cursor(Cursor::Crosshair)
        .on_pointer(move |pointer| {
            if pointer.phase == Phase::Down && !frame.contains(pointer.position) {
                return None;
            }
            Some(Message::Plot(PlotEvent {
                phase: pointer.phase,
                position: normalize(frame, pointer.position),
                frame: [frame.width(), frame.height()],
                shift: pointer.modifiers.shift,
            }))
        });
    vec![canvas]
}

fn normalize(frame: Rect, position: Vec2) -> Vec2 {
    Vec2::new(
        (position.x - frame.min.x) / frame.width().max(1.0),
        (frame.max.y - position.y) / frame.height().max(1.0),
    )
}

fn range(filters: &[Filter], column: usize) -> Option<(f32, f32)> {
    filters
        .iter()
        .find(|filter| filter.column() == column)
        .and_then(|filter| filter.range())
        .map(|(minimum, maximum)| (minimum as f32, maximum as f32))
}

fn summary_text(
    plot: &Plot,
    table: &Table,
    readout: Readout,
    language: Language,
    fallback: &str,
) -> String {
    let unit = grana_measure::Unit::length(table.space()).suffix();
    match (plot, readout) {
        (
            Plot::Histogram(histogram),
            Readout::Bin {
                low,
                high,
                total: bin_total,
                gated,
            },
        ) => {
            let column = &table.columns()[histogram.column()];
            let places = column.decimals() as usize;
            let unit = column.unit().suffix();
            grana_i18n::measure::bin_readout(
                language,
                &grana_measure::number(f64::from(low), places),
                &grana_measure::number(f64::from(high), places),
                unit,
                gated,
                bin_total,
            )
        }
        (Plot::Categories(categories), Readout::Category(index)) => {
            let column = &table.columns()[categories.column()];
            let name = grana_chart::describe::column(language, column);
            let label = categories.category(index).unwrap_or_default();
            let total = categories.count(index);
            let gated = categories.gated(index);
            let mut text = format!("{name} · {label} · n={total}");
            if gated != total {
                text.push_str(&format!(
                    " · {}",
                    grana_i18n::measure::gated_count(language, gated, total)
                ));
            }
            text
        }
        (Plot::Scatter(scatter), Readout::Cell { x, y, observation }) => {
            let first = &table.columns()[scatter.x()];
            let second = &table.columns()[scatter.y()];
            let x_places = first.decimals() as usize;
            let y_places = second.decimals() as usize;
            let mut text = format!(
                "{} {} {} · {} {} {}",
                crate::text::column(language, first.label()),
                grana_measure::number(f64::from(x), x_places),
                first.unit().suffix(),
                crate::text::column(language, second.label()),
                grana_measure::number(f64::from(y), y_places),
                second.unit().suffix()
            );
            if let Some(observation) = observation {
                text.push_str(&located(observation, language));
            }
            text
        }
        (Plot::Distribution(distribution), Readout::Group(index)) => {
            let Some(group) = distribution.groups().get(index) else {
                return String::new();
            };
            let group_label = grana_i18n::measure::distribution_group(language, group.label());
            let column = &table.columns()[distribution.column()];
            let places = column.decimals() as usize;
            let unit = column.unit().suffix();
            let gating = distribution.gated() < distribution.total();
            let series = if gating {
                group.gated()
            } else {
                Some(group.total())
            };
            let Some(series) = series else {
                return format!(
                    "{group_label} · {}",
                    grana_i18n::measure::no_gated_samples(language)
                );
            };
            let median = grana_measure::number(series.median(), places);
            let low = grana_measure::number(series.lower_quartile(), places);
            let high = grana_measure::number(series.upper_quartile(), places);
            let mean = grana_measure::number(series.mean(), places);
            let deviation = grana_measure::number(series.deviation(), places);
            let mut text = format!(
                "{group_label} · n={} · {} · IQR {low}–{high} · {} · σ {deviation}",
                series.count(),
                grana_i18n::measure::median(language, &median, unit),
                grana_i18n::measure::mean(language, &mean, unit)
            );
            if series.count() < group.total().count() {
                text.push_str(&format!(
                    " · {}",
                    grana_i18n::measure::gated_count(
                        language,
                        series.count(),
                        group.total().count()
                    )
                ));
            }
            text
        }
        (Plot::Trend(trend), Readout::Frame { time, point }) => {
            let column = &table.columns()[trend.column()];
            let places = column.decimals() as usize;
            let unit = column.unit().suffix();
            match point.and_then(|index| trend.points().get(index)) {
                Some(point) => {
                    let mean = grana_measure::number(f64::from(point.value()), places);
                    let low = grana_measure::number(f64::from(point.lower()), places);
                    let high = grana_measure::number(f64::from(point.upper()), places);
                    format!(
                        "{} · {} · 95% CI {low}–{high} · n={}",
                        grana_i18n::measure::frame(language, time + 1),
                        grana_i18n::measure::mean(language, &mean, unit),
                        point.count()
                    )
                }
                None => format!(
                    "{} · {}",
                    grana_i18n::measure::frame(language, time + 1),
                    grana_i18n::measure::no_samples(language)
                ),
            }
        }
        (Plot::Ripley(ripley), Readout::Radius { radius, point }) => {
            match point.and_then(|index| ripley.points().get(index)) {
                Some(point) => {
                    let value = format!("{:.3}", point.value());
                    let low = format!("{:.3}", point.lower());
                    let high = format!("{:.3}", point.upper());
                    let readout = grana_i18n::measure::radial_readout(
                        language,
                        &format!("{radius:.2} {unit}"),
                        &value,
                        &low,
                        &high,
                        point.frames(),
                    );
                    if point.beyond() {
                        format!(
                            "{readout} · {}",
                            grana_i18n::measure::ripley_outside(language)
                        )
                    } else {
                        readout
                    }
                }
                None => grana_i18n::measure::no_spatial(language).to_string(),
            }
        }
        (Plot::NearestNeighbour(nearest), Readout::Radius { radius, point }) => {
            match point.and_then(|index| nearest.points().get(index)) {
                Some(point) => {
                    let value = format!("{:.3}", point.value());
                    let low = format!("{:.3}", point.lower());
                    let high = format!("{:.3}", point.upper());
                    let expected = format!("{:.3}", point.expected());
                    grana_i18n::measure::nearest_readout(
                        language,
                        &format!("{radius:.2} {unit}"),
                        &value,
                        &low,
                        &high,
                        &expected,
                        point.frames(),
                    )
                }
                None => grana_i18n::measure::no_spatial(language).to_string(),
            }
        }
        (Plot::Enrichment(enrichment), Readout::Enrichment(pair)) => {
            let Some(pair) = enrichment.pairs().get(pair) else {
                return fallback.to_string();
            };
            let left = enrichment.classes()[pair.index()].code();
            let right = enrichment.classes()[pair.neighbour()].code();
            grana_i18n::measure::enrichment_readout(
                language,
                left,
                right,
                &format!("{:.3}", pair.observed()),
                &format!("{:.2}", pair.z()),
                &grana_measure::csv::scientific(pair.q()),
                &format!("{:.2}", pair.ccr()),
            )
        }
        _ => fallback.to_string(),
    }
}
fn located(observation: Observation, language: Language) -> String {
    match (
        observation.time(),
        observation.object(),
        observation.track(),
    ) {
        (Some(time), Some(object), _) => {
            grana_i18n::measure::located_object(language, time + 1, object.raw() as usize)
        }
        (_, _, Some(track)) => grana_i18n::measure::located_track(language, track.raw() as usize),
        (Some(time), _, _) => grana_i18n::measure::located_frame(language, time + 1),
        _ => String::new(),
    }
}

fn histogram_readout(histogram: &Histogram, frame: Rect, pointer: Vec2) -> Readout {
    let bins = histogram.bins();
    if bins == 0 {
        return Readout::None;
    }
    let position = ((pointer.x - frame.min.x) / frame.width().max(1.0)).clamp(0.0, 1.0);
    let bin = ((position * bins as f32) as usize).min(bins - 1);
    let (low, high) = histogram.bin_range(bin);
    Readout::Bin {
        low,
        high,
        total: histogram.total(bin),
        gated: histogram.gated(bin),
    }
}

fn category_readout(categories: &CategoryPlot, frame: Rect, pointer: Vec2) -> Readout {
    match grana_chart::group_at(frame, categories.categories().len(), pointer) {
        Some(index) => Readout::Category(index),
        None => Readout::None,
    }
}

fn scatter_axes(scatter: &Scatter) -> (Axis, Axis) {
    (
        Axis::new(scatter.x_low(), scatter.x_high(), 5),
        Axis::new(scatter.y_low(), scatter.y_high(), 4),
    )
}

fn scatter_readout(
    scatter: &Scatter,
    table: &Table,
    measure: &Measure,
    frame: Rect,
    pointer: Vec2,
) -> Readout {
    let (x_axis, y_axis) = scatter_axes(scatter);
    let x = x_axis.value_at_x(frame, pointer.x);
    let y = y_axis.value_at_y(frame, pointer.y);
    let observation = measure
        .nearest_row([x, y], [frame.width(), frame.height()])
        .map(|row| row as usize)
        .filter(|row| {
            let (Some(x_value), Some(y_value)) = (
                table
                    .cached_value(*row, scatter.x())
                    .and_then(Measured::present),
                table
                    .cached_value(*row, scatter.y())
                    .and_then(Measured::present),
            ) else {
                return false;
            };
            let centre = Vec2::new(
                x_axis.x(frame, x_value as f32),
                y_axis.y(frame, y_value as f32),
            );
            centre.distance(pointer) <= HOVER_REACH
        })
        .map(|row| table.observation(row));
    Readout::Cell { x, y, observation }
}

fn distribution_readout(distribution: &Distribution, frame: Rect, pointer: Vec2) -> Readout {
    match grana_chart::group_at(frame, distribution.groups().len(), pointer) {
        Some(index) => Readout::Group(index),
        None => Readout::None,
    }
}

fn trend_axis(trend: &Trend) -> Axis {
    Axis::frames(1.0, trend.frames().max(2) as f32, 5)
}

fn trend_readout(trend: &Trend, frame: Rect, pointer: Vec2) -> Readout {
    let value = trend_axis(trend).value_at_x(frame, pointer.x);
    let last = trend.frames().max(1);
    let time = ((value.round() as i64) - 1).clamp(0, last as i64 - 1) as u32;
    let point = trend.points().iter().position(|point| point.time() == time);
    Readout::Frame { time, point }
}

fn ripley_axis(ripley: &Ripley) -> Axis {
    Axis::new(0.0, ripley.radius(), 5)
}

fn nearest_readout(nearest: &NearestNeighbour, frame: Rect, pointer: Vec2) -> Readout {
    let radius = ripley_axis_of(nearest.radius())
        .value_at_x(frame, pointer.x)
        .clamp(0.0, nearest.radius());
    let point = nearest
        .points()
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            (left.radius() - radius)
                .abs()
                .total_cmp(&(right.radius() - radius).abs())
        })
        .map(|(index, _)| index);
    Readout::Radius { radius, point }
}

fn enrichment_readout(enrichment: &Enrichment, frame: Rect, pointer: Vec2) -> Readout {
    if !frame.contains(pointer) {
        return Readout::None;
    }
    let count = enrichment.classes().len();
    if count == 0 {
        return Readout::None;
    }
    let column = (((pointer.x - frame.min.x) / frame.width().max(1.0)) * count as f32) as usize;
    let row = (((frame.max.y - pointer.y) / frame.height().max(1.0)) * count as f32) as usize;
    Readout::Enrichment(row.min(count - 1) * count + column.min(count - 1))
}

fn ripley_axis_of(radius: f32) -> Axis {
    Axis::new(0.0, radius, 5)
}

fn ripley_readout(ripley: &Ripley, frame: Rect, pointer: Vec2) -> Readout {
    let radius = ripley_axis(ripley)
        .value_at_x(frame, pointer.x)
        .clamp(0.0, ripley.radius());
    let point = ripley
        .points()
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| {
            (left.radius() - radius)
                .abs()
                .total_cmp(&(right.radius() - radius).abs())
        })
        .map(|(index, _)| index);
    Readout::Radius { radius, point }
}

fn group_index(distribution: &Distribution, observation: Observation) -> Option<usize> {
    let groups = distribution.groups();
    if groups.len() == 1 {
        return Some(0);
    }
    let time = observation.time()?;
    groups.iter().position(|group| group.time() == Some(time))
}

fn push_vertex(vertices: &mut Vec<Vec2>, vertex: Vec2) {
    if vertices
        .last()
        .is_none_or(|last| last.distance(vertex) > LASSO_STEP)
    {
        vertices.push(vertex);
    }
}

fn probe_inside(event: PlotEvent) -> Option<(Vec2, [f32; 2])> {
    inside(event.position).then(|| (event.position.clamp(Vec2::ZERO, Vec2::ONE), event.frame))
}

fn positive(span: f32) -> bool {
    span.partial_cmp(&0.0) == Some(std::cmp::Ordering::Greater)
}

fn probe_category(
    categories: &CategoryPlot,
    table: &Table,
    measure: &Measure,
    event: PlotEvent,
) -> Option<u32> {
    let (position, _) = probe_inside(event)?;
    let count = categories.categories().len();
    if count == 0 {
        return None;
    }
    let slot = (position.x * count as f32)
        .floor()
        .clamp(0.0, count as f32 - 1.0) as u32;
    measure.rows().iter().copied().find(|row| {
        table
            .cached_value(*row as usize, categories.column())
            .and_then(Measured::present)
            .is_some_and(|value| value.is_finite() && value == f64::from(slot))
    })
}

fn probe_histogram(
    histogram: &Histogram,
    table: &Table,
    measure: &Measure,
    event: PlotEvent,
) -> Option<u32> {
    let (position, [width, _]) = probe_inside(event)?;
    let column = histogram.column();
    let span = histogram.high() - histogram.low();
    if !positive(span) {
        return None;
    }
    let click = histogram_value(histogram, position.x);
    let row = table.nearest(measure.rows(), &[column], &[click], &[width])?;
    let value = table
        .cached_value(row as usize, column)
        .and_then(Measured::present)? as f32;
    let distance = ((value - click) / span).abs() * width;
    (distance <= HOVER_REACH).then_some(row)
}

fn probe_scatter(
    scatter: &Scatter,
    table: &Table,
    measure: &Measure,
    event: PlotEvent,
) -> Option<u32> {
    let (position, [width, height]) = probe_inside(event)?;
    let click = [
        scatter_x(scatter, position.x),
        scatter_y(scatter, position.y),
    ];
    let row = measure.nearest_row(click, [width, height])?;
    scatter_within(scatter, table, row, click, event)
}

fn probe_distribution(
    distribution: &Distribution,
    table: &Table,
    measure: &Measure,
    event: PlotEvent,
) -> Option<u32> {
    let (position, [width, height]) = probe_inside(event)?;
    let group = group_from_position(distribution, position.x)?;
    let click = distribution_value(distribution, position.y);
    let span = distribution.high() - distribution.low();
    if !positive(span) {
        return None;
    }
    let row = nearest_group_row(table, measure.rows(), distribution, group, click)?;
    let value = table
        .cached_value(row as usize, distribution.column())
        .and_then(Measured::present)? as f32;
    let x = 0.5 + group as f32;
    let groups = distribution.groups().len().max(1) as f32;
    let dx = ((x / groups) - position.x).abs() * width;
    let dy = ((value - click) / span).abs() * height;
    dx.hypot(dy).le(&HOVER_REACH).then_some(row)
}

fn probe_trend(trend: &Trend, table: &Table, measure: &Measure, event: PlotEvent) -> Option<u32> {
    let (position, [width, height]) = probe_inside(event)?;
    let (time, click) = trend_target(trend, position)?;
    let row = nearest_trend_row(table, measure.rows(), trend, time, click)?;
    let value = table
        .cached_value(row as usize, trend.column())
        .and_then(Measured::present)? as f32;
    let frames = trend.frames().max(2) as f32 - 1.0;
    let span = trend.high() - trend.low();
    if !positive(span) {
        return None;
    }
    let dx = ((time + 1) as f32 - 1.0 - position.x * frames).abs() / frames * width;
    let dy = ((value - click) / span).abs() * height;
    dx.hypot(dy).le(&HOVER_REACH).then_some(row)
}

fn scatter_within(
    scatter: &Scatter,
    table: &Table,
    row: u32,
    click: [f32; 2],
    event: PlotEvent,
) -> Option<u32> {
    let x_span = scatter.x_high() - scatter.x_low();
    let y_span = scatter.y_high() - scatter.y_low();
    if !positive(x_span) || !positive(y_span) {
        return None;
    }
    let x = table
        .cached_value(row as usize, scatter.x())
        .and_then(Measured::present)? as f32;
    let y = table
        .cached_value(row as usize, scatter.y())
        .and_then(Measured::present)? as f32;
    let dx = ((x - click[0]) / x_span).abs() * event.frame[0];
    let dy = ((y - click[1]) / y_span).abs() * event.frame[1];
    dx.hypot(dy).le(&HOVER_REACH).then_some(row)
}

fn update_preview(
    event: PlotEvent,
    plot: &Plot,
    table: &Table,
    measure: &Measure,
    workspace: &mut Workspace,
) {
    match event.phase {
        Phase::Down => workspace.preview = None,
        Phase::Hover if workspace.drag.origin.is_none() => {
            let next = measure.set().and_then(|set| {
                probe_row(plot, table, measure, event)
                    .map(|row| (set, table.observation(row as usize)))
            });
            if next != workspace.preview {
                workspace.preview = next;
            }
        }
        _ => {}
    }
}

fn probe_row(plot: &Plot, table: &Table, measure: &Measure, event: PlotEvent) -> Option<u32> {
    match plot {
        Plot::Histogram(histogram) => probe_histogram(histogram, table, measure, event),
        Plot::Categories(categories) => probe_category(categories, table, measure, event),
        Plot::Scatter(scatter) => probe_scatter(scatter, table, measure, event),
        Plot::Distribution(distribution) => probe_distribution(distribution, table, measure, event),
        Plot::Trend(trend) => probe_trend(trend, table, measure, event),
        Plot::Ripley(_) | Plot::NearestNeighbour(_) | Plot::Enrichment(_) => None,
    }
}

pub(crate) fn apply(
    event: PlotEvent,
    measure: &Measure,
    scene: Option<&grana_scene::Scene>,
    pane: usize,
    camera: &mut grana_display::Camera,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
) {
    if matches!(event.phase, Phase::Leave) {
        if workspace.drag.origin.is_none() {
            workspace.preview = None;
        }
        return;
    }
    let (Some(table), Some(plot)) = (measure.table(), measure.plot()) else {
        return;
    };
    update_preview(event, plot, table, measure, workspace);
    let mut focus = None;
    match plot {
        Plot::Histogram(histogram) => histogram_apply(
            event, measure, table, histogram, workspace, commands, &mut focus,
        ),
        Plot::Categories(categories) => category_apply(
            event, measure, table, categories, workspace, commands, &mut focus,
        ),
        Plot::Scatter(scatter) => scatter_apply(
            event, measure, table, scatter, workspace, commands, &mut focus,
        ),
        Plot::Distribution(distribution) => distribution_apply(
            event,
            measure,
            table,
            distribution,
            workspace,
            commands,
            &mut focus,
        ),
        Plot::Trend(trend) => trend_apply(
            event, measure, table, trend, workspace, commands, &mut focus,
        ),
        Plot::Ripley(_) | Plot::NearestNeighbour(_) | Plot::Enrichment(_) => {
            if workspace.drag.view.is_some() {
                workspace.drag = PlotDrag::default();
            }
        }
    }
    if let Some((set, observation)) = focus
        && let Some(scene) = scene
    {
        crate::fitting::focus_observation(scene, set, observation, pane, camera, workspace);
    }
}

fn histogram_apply(
    event: PlotEvent,
    measure: &Measure,
    table: &Table,
    histogram: &Histogram,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
    focus: &mut Option<(ObjectSetId, Observation)>,
) {
    if workspace
        .drag
        .view
        .is_some_and(|view| view != MeasureView::Histogram)
    {
        workspace.drag = PlotDrag::default();
    }
    let raw = event.position;
    let position = raw.clamp(Vec2::ZERO, Vec2::ONE);
    match event.phase {
        Phase::Down => {
            workspace.drag.view = Some(MeasureView::Histogram);
            workspace.drag.gate = Some(BrushKind::Rectangle);
            workspace.drag.origin = Some(position);
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Move => {
            if let Some(origin) = workspace.drag.origin
                && origin.distance(position) > BRUSH_SLOP
            {
                workspace.drag.moved = true;
            }
        }
        Phase::Hover => {}
        Phase::Up => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            let moved = workspace.drag.moved || origin.distance(position) > BRUSH_SLOP;
            if moved {
                let from = histogram_value(histogram, origin.x);
                let to = histogram_value(histogram, position.x);
                if (position.x - origin.x).abs() >= BRUSH_SLOP {
                    commands.push(Command::SetGate {
                        column: histogram.column(),
                        minimum: f64::from(from.min(to)),
                        maximum: f64::from(from.max(to)),
                    });
                }
            } else if inside(raw)
                && let Some(set) = measure.set()
                && let Some(row) = probe_histogram(histogram, table, measure, event)
            {
                let observation = table.observation(row as usize);
                locate_observation(set, observation, commands);
                *focus = Some((set, observation));
            }
            workspace.drag.origin = None;
            workspace.drag.moved = false;
        }
        Phase::Leave | Phase::Cancel => workspace.drag = PlotDrag::default(),
    }
}

fn category_apply(
    event: PlotEvent,
    measure: &Measure,
    table: &Table,
    categories: &CategoryPlot,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
    focus: &mut Option<(ObjectSetId, Observation)>,
) {
    let view = categories.view();
    if workspace.drag.view.is_some_and(|held| held != view) {
        workspace.drag = PlotDrag::default();
    }
    let raw = event.position;
    let position = raw.clamp(Vec2::ZERO, Vec2::ONE);
    match event.phase {
        Phase::Down => {
            workspace.drag.view = Some(view);
            workspace.drag.gate = Some(BrushKind::Rectangle);
            workspace.drag.origin = Some(position);
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Move => {
            if let Some(origin) = workspace.drag.origin
                && origin.distance(position) > BRUSH_SLOP
            {
                workspace.drag.moved = true;
            }
        }
        Phase::Hover => {}
        Phase::Up => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            let moved = workspace.drag.moved || origin.distance(position) > BRUSH_SLOP;
            if moved {
                let count = categories.categories().len();
                if count > 0 && (position.x - origin.x).abs() >= BRUSH_SLOP {
                    let slot = |x: f32| {
                        (x.clamp(1.0e-6, 1.0 - 1.0e-6) * count as f32)
                            .floor()
                            .clamp(0.0, count as f32 - 1.0) as u32
                    };
                    let (from, to) = (slot(origin.x), slot(position.x));
                    let selected = (from.min(to)..=from.max(to)).collect::<Vec<_>>();
                    commands.push(Command::SetCategoryGate {
                        column: categories.column(),
                        categories: selected,
                    });
                }
            } else if inside(raw)
                && let Some(set) = measure.set()
                && let Some(row) = probe_category(categories, table, measure, event)
            {
                let observation = table.observation(row as usize);
                locate_observation(set, observation, commands);
                *focus = Some((set, observation));
            }
            workspace.drag.origin = None;
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Leave | Phase::Cancel => workspace.drag = PlotDrag::default(),
    }
}

fn scatter_apply(
    event: PlotEvent,
    measure: &Measure,
    table: &Table,
    scatter: &Scatter,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
    focus: &mut Option<(ObjectSetId, Observation)>,
) {
    if workspace
        .drag
        .view
        .is_some_and(|view| view != MeasureView::Scatter)
    {
        workspace.drag = PlotDrag::default();
    }
    let raw = event.position;
    let position = raw.clamp(Vec2::ZERO, Vec2::ONE);
    match event.phase {
        Phase::Down => {
            workspace.drag.view = Some(MeasureView::Scatter);
            workspace.drag.gate = Some(if event.shift {
                BrushKind::Rectangle
            } else {
                BrushKind::Lasso
            });
            workspace.drag.origin = Some(position);
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Move => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            if origin.distance(position) > BRUSH_SLOP {
                workspace.drag.moved = true;
            }
            if workspace.drag.moved && workspace.drag.gate == Some(BrushKind::Lasso) {
                push_vertex(&mut workspace.drag.vertices, position);
            }
        }
        Phase::Hover => {}
        Phase::Up => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            let moved = workspace.drag.moved || origin.distance(position) > BRUSH_SLOP;
            if moved {
                if workspace.drag.gate == Some(BrushKind::Lasso) {
                    push_vertex(&mut workspace.drag.vertices, position);
                    let points = workspace
                        .drag
                        .vertices
                        .iter()
                        .map(|vertex| [scatter_x(scatter, vertex.x), scatter_y(scatter, vertex.y)])
                        .collect::<Vec<_>>();
                    if let Some(lasso) = Lasso::new(scatter.x(), scatter.y(), points) {
                        commands.push(Command::SetLasso(Some(lasso)));
                    }
                } else {
                    let x_categories = scatter.x_categories().map(|categories| categories.len());
                    let y_categories = scatter.y_categories().map(|categories| categories.len());
                    if let Some(count) = x_categories {
                        if (position.x - origin.x).abs() >= BRUSH_SLOP {
                            let slot = |x: f32| {
                                (x.clamp(1.0e-6, 1.0 - 1.0e-6) * count as f32)
                                    .floor()
                                    .clamp(0.0, count as f32 - 1.0)
                                    as u32
                            };
                            let (from, to) = (slot(origin.x), slot(position.x));
                            let selected = (from.min(to)..=from.max(to)).collect::<Vec<_>>();
                            commands.push(Command::SetCategoryGate {
                                column: scatter.x(),
                                categories: selected,
                            });
                        }
                    } else if (position.x - origin.x).abs() >= BRUSH_SLOP {
                        let from_x = scatter_x(scatter, origin.x);
                        let to_x = scatter_x(scatter, position.x);
                        commands.push(Command::SetGate {
                            column: scatter.x(),
                            minimum: f64::from(from_x.min(to_x)),
                            maximum: f64::from(from_x.max(to_x)),
                        });
                    }
                    if let Some(count) = y_categories {
                        if (position.y - origin.y).abs() >= BRUSH_SLOP {
                            let slot = |y: f32| {
                                (y.clamp(1.0e-6, 1.0 - 1.0e-6) * count as f32)
                                    .floor()
                                    .clamp(0.0, count as f32 - 1.0)
                                    as u32
                            };
                            let (from, to) = (slot(origin.y), slot(position.y));
                            let selected = (from.min(to)..=from.max(to)).collect::<Vec<_>>();
                            commands.push(Command::SetCategoryGate {
                                column: scatter.y(),
                                categories: selected,
                            });
                        }
                    } else if (position.y - origin.y).abs() >= BRUSH_SLOP {
                        let from_y = scatter_y(scatter, origin.y);
                        let to_y = scatter_y(scatter, position.y);
                        commands.push(Command::SetGate {
                            column: scatter.y(),
                            minimum: f64::from(from_y.min(to_y)),
                            maximum: f64::from(from_y.max(to_y)),
                        });
                    }
                }
            } else if inside(raw)
                && let Some(set) = measure.set()
                && let Some(row) = probe_scatter(scatter, table, measure, event)
            {
                let observation = table.observation(row as usize);
                locate_observation(set, observation, commands);
                *focus = Some((set, observation));
            }
            workspace.drag.origin = None;
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Leave | Phase::Cancel => workspace.drag = PlotDrag::default(),
    }
}

fn distribution_apply(
    event: PlotEvent,
    measure: &Measure,
    table: &Table,
    distribution: &Distribution,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
    focus: &mut Option<(ObjectSetId, Observation)>,
) {
    if workspace
        .drag
        .view
        .is_some_and(|view| view != MeasureView::Distribution)
    {
        workspace.drag = PlotDrag::default();
    }
    let raw = event.position;
    let position = raw.clamp(Vec2::ZERO, Vec2::ONE);
    match event.phase {
        Phase::Down => {
            workspace.drag.view = Some(MeasureView::Distribution);
            workspace.drag.gate = Some(BrushKind::Rectangle);
            workspace.drag.origin = Some(position);
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Move => {
            if let Some(origin) = workspace.drag.origin
                && origin.distance(position) > BRUSH_SLOP
            {
                workspace.drag.moved = true;
            }
        }
        Phase::Hover => {}
        Phase::Up => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            let moved = workspace.drag.moved || origin.distance(position) > BRUSH_SLOP;
            if moved {
                if (position.y - origin.y).abs() >= BRUSH_SLOP {
                    let from = distribution_value(distribution, origin.y);
                    let to = distribution_value(distribution, position.y);
                    commands.push(Command::SetGate {
                        column: distribution.column(),
                        minimum: f64::from(from.min(to)),
                        maximum: f64::from(from.max(to)),
                    });
                }
            } else if inside(raw)
                && let Some(set) = measure.set()
                && let Some(row) = probe_distribution(distribution, table, measure, event)
            {
                let observation = table.observation(row as usize);
                locate_observation(set, observation, commands);
                *focus = Some((set, observation));
            }
            workspace.drag.origin = None;
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Leave | Phase::Cancel => workspace.drag = PlotDrag::default(),
    }
}

fn distribution_value(distribution: &Distribution, position: f32) -> f32 {
    let low = distribution.low();
    low + position.clamp(0.0, 1.0) * (distribution.high() - low)
}

fn trend_apply(
    event: PlotEvent,
    measure: &Measure,
    table: &Table,
    trend: &Trend,
    workspace: &mut Workspace,
    commands: &mut Vec<Command>,
    focus: &mut Option<(ObjectSetId, Observation)>,
) {
    if workspace
        .drag
        .view
        .is_some_and(|view| view != MeasureView::Trend)
    {
        workspace.drag = PlotDrag::default();
    }
    let raw = event.position;
    let position = raw.clamp(Vec2::ZERO, Vec2::ONE);
    match event.phase {
        Phase::Down => {
            workspace.drag.view = Some(MeasureView::Trend);
            workspace.drag.gate = Some(BrushKind::Rectangle);
            workspace.drag.origin = Some(position);
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Move => {
            if let Some(origin) = workspace.drag.origin
                && origin.distance(position) > BRUSH_SLOP
            {
                workspace.drag.moved = true;
            }
        }
        Phase::Hover => {}
        Phase::Up => {
            let Some(origin) = workspace.drag.origin else {
                return;
            };
            let moved = workspace.drag.moved || origin.distance(position) > BRUSH_SLOP;
            if moved {
                if (position.y - origin.y).abs() >= BRUSH_SLOP {
                    let from = trend_value(trend, origin.y);
                    let to = trend_value(trend, position.y);
                    commands.push(Command::SetGate {
                        column: trend.column(),
                        minimum: f64::from(from.min(to)),
                        maximum: f64::from(from.max(to)),
                    });
                }
            } else if inside(raw)
                && let Some(set) = measure.set()
                && let Some(row) = probe_trend(trend, table, measure, event)
            {
                let observation = table.observation(row as usize);
                locate_observation(set, observation, commands);
                *focus = Some((set, observation));
            }
            workspace.drag.origin = None;
            workspace.drag.moved = false;
            workspace.drag.vertices.clear();
        }
        Phase::Leave | Phase::Cancel => workspace.drag = PlotDrag::default(),
    }
}

fn trend_value(trend: &Trend, position: f32) -> f32 {
    let low = trend.low();
    low + position.clamp(0.0, 1.0) * (trend.high() - low)
}

fn trend_target(trend: &Trend, position: Vec2) -> Option<(u32, f32)> {
    let frames = trend.frames();
    if frames == 0 {
        return None;
    }
    let value = 1.0 + position.x.clamp(0.0, 1.0) * (frames.max(2) as f32 - 1.0);
    let time = ((value.round() as i64) - 1).clamp(0, frames as i64 - 1) as u32;
    Some((time, trend_value(trend, position.y)))
}

fn nearest_trend_row(
    table: &Table,
    rows: &[u32],
    trend: &Trend,
    time: u32,
    value: f32,
) -> Option<u32> {
    let column = trend.column();
    let mut best = None;
    let mut closest = f64::INFINITY;
    for row in rows {
        if table.observation(*row as usize).time() != Some(time) {
            continue;
        }
        let Some(current) = table
            .cached_value(*row as usize, column)
            .and_then(Measured::present)
        else {
            continue;
        };
        let distance = (current - f64::from(value)).abs();
        if distance < closest {
            closest = distance;
            best = Some(*row);
        }
    }
    best
}

fn group_from_position(distribution: &Distribution, position: f32) -> Option<usize> {
    let count = distribution.groups().len();
    if count == 0 {
        return None;
    }
    Some(
        (position.clamp(0.0, 1.0) * count as f32)
            .floor()
            .min(count as f32 - 1.0) as usize,
    )
}

fn nearest_group_row(
    table: &Table,
    rows: &[u32],
    distribution: &Distribution,
    group: usize,
    value: f32,
) -> Option<u32> {
    let groups = distribution.groups();
    let target = groups.get(group)?.time();
    let split = groups.len() > 1;
    let column = distribution.column();
    let mut best = None;
    let mut closest = f64::INFINITY;
    for row in rows {
        if split && table.observation(*row as usize).time() != target {
            continue;
        }
        let Some(current) = table
            .cached_value(*row as usize, column)
            .and_then(Measured::present)
        else {
            continue;
        };
        let distance = (current - f64::from(value)).abs();
        if distance < closest {
            closest = distance;
            best = Some(*row);
        }
    }
    best
}

fn inside(position: Vec2) -> bool {
    (0.0..=1.0).contains(&position.x) && (0.0..=1.0).contains(&position.y)
}

fn histogram_value(histogram: &Histogram, position: f32) -> f32 {
    histogram.low() + position.clamp(0.0, 1.0) * (histogram.high() - histogram.low())
}

fn scatter_x(scatter: &Scatter, position: f32) -> f32 {
    scatter.x_low() + position.clamp(0.0, 1.0) * (scatter.x_high() - scatter.x_low())
}

fn scatter_y(scatter: &Scatter, position: f32) -> f32 {
    scatter.y_low() + position.clamp(0.0, 1.0) * (scatter.y_high() - scatter.y_low())
}

pub(crate) fn locate(
    measure: &Measure,
    row: usize,
    commands: &mut Vec<Command>,
) -> Option<(ObjectSetId, Observation)> {
    let table = measure.table()?;
    let &index = measure.rows().get(row)?;
    let set = measure.set()?;
    let observation = table.observation(index as usize);
    locate_observation(set, observation, commands);
    Some((set, observation))
}

fn locate_observation(set: ObjectSetId, observation: Observation, commands: &mut Vec<Command>) {
    match (
        observation.time(),
        observation.object(),
        observation.track(),
    ) {
        (Some(time), Some(object), _) => {
            commands.push(Command::SetTime(time));
            commands.push(Command::Select(Some(Selection {
                set,
                item: Item::Object(object),
            })));
        }
        (_, _, Some(track)) => {
            commands.push(Command::Select(Some(Selection {
                set,
                item: Item::Track(track),
            })));
        }
        (Some(time), _, _) => commands.push(Command::SetTime(time)),
        _ => {}
    }
}

pub(crate) fn clear_gates(measure: &Measure, commands: &mut Vec<Command>) {
    let axes = measure.axes();
    let view = measure.view();
    let gated = |column: usize| match view {
        MeasureView::Table => false,
        MeasureView::Histogram => column == axes[0],
        MeasureView::Scatter => column == axes[0] || column == axes[1],
        MeasureView::Distribution => column == axes[0],
        MeasureView::Trend => column == axes[0],
        MeasureView::Ripley | MeasureView::NearestNeighbour | MeasureView::Enrichment => false,
    };
    let mut indices = measure
        .filters()
        .iter()
        .enumerate()
        .filter(|(_, filter)| gated(filter.column()))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    indices.sort_unstable_by(|left, right| right.cmp(left));
    for index in indices {
        commands.push(Command::RemoveFilter(index));
    }
    if measure.lasso().is_some() {
        commands.push(Command::SetLasso(None));
    }
}
