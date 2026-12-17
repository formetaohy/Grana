use glam::Vec2;
use grana_i18n::Language;
use grana_measure::{
    Aggregate, Column, Filter, Group, Grouping, MeasureView, Measured, PlotAxis, Quantile, Scope,
};
use grana_scene::{Item, ObjectSetId, Selection};
use grana_session::Command;
use grana_ui::{
    Align, Axis, BuildContext, Color, Corners, Cursor, Element, Icon, IconStyle, Key, Length,
    Level, Rect, Role, State, TextStyle, icon,
};

use crate::message::Message;
use crate::state::{DistributionStyle, View};
use crate::view;

const ROW_HEIGHT: f32 = 28.0;
const HEADER_HEIGHT: f32 = 32.0;
const MIN_COLUMN_WIDTH: f32 = 58.0;
const TOOLBAR_HEIGHT: f32 = 32.0;
const CLASSES: [u32; 7] = [2, 3, 4, 5, 6, 7, 8];
const CLASSES_DEFAULT: u32 = 3;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Vec<Element<'a, Message>> {
    if state.scene.objects.is_empty() {
        let language = ctx.language();
        return vec![
            view::empty_state(
                ctx,
                Icon::Table,
                grana_i18n::measure::no_measurements(language),
            )
            .at(rect),
        ];
    }
    let mut elements = Vec::new();
    let mut top = rect.min.y;
    elements.extend(toolbar(
        ctx,
        state,
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), TOOLBAR_HEIGHT)),
    ));
    top += TOOLBAR_HEIGHT;
    if let Some(row) = plugin_params(
        ctx,
        state,
        Rect::from_min_size(
            Vec2::new(rect.min.x, top),
            Vec2::new(rect.width(), TOOLBAR_HEIGHT),
        ),
    ) {
        elements.push(row);
        top += TOOLBAR_HEIGHT;
    }
    let measured = state.measure.table().is_some();
    let mode = state.measure.view();
    if measured && mode != MeasureView::Table {
        let bar = Rect::from_min_size(
            Vec2::new(rect.min.x, top + 6.0),
            Vec2::new(rect.width(), 30.0),
        );
        let items = plot_bar(ctx, state, bar);
        if !items.is_empty() {
            elements.extend(items);
            top += 36.0;
        }
    }
    elements.extend(filters(ctx, state, rect, &mut top));
    top += 8.0;
    let body = Rect::from_min_max(Vec2::new(rect.min.x, top), rect.max);
    if measured && mode != MeasureView::Table {
        elements.extend(crate::plot::view(ctx, state, body));
    } else {
        elements.extend(table(ctx, state, body));
    }
    elements
}

fn plugin_params<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Option<Element<'a, Message>> {
    let (pinned, current) = state.measure.plugin()?;
    let capability = grana_plugin_api::Capability::Measure;
    let entry = grana_plugin_host::Registry::installed()
        .entries()
        .into_iter()
        .find(|entry| entry.name() == pinned.name())?;
    let declared = entry.parameters(capability);
    if declared.is_empty() {
        return None;
    }
    let mut base = entry.defaults(capability);
    for ((slot, held), parameter) in base.iter_mut().zip(current.iter()).zip(declared.iter()) {
        *slot = parameter.clamp(*held);
    }
    let pinned = pinned.clone();
    let mut children = Vec::new();
    for (index, parameter) in declared.iter().enumerate() {
        let hop = pinned.clone();
        let values = base.clone();
        children.push(view::slider_event(
            ctx,
            &format!("measure.plugin.{index}"),
            Some(&parameter.name),
            base[index],
            parameter.minimum..=parameter.maximum,
            &format!("{:.3}", base[index]),
            move |next| {
                let mut next_values = values.clone();
                next_values[index] = next;
                Message::Command(Command::SetMeasurePlugin(Some((hop.clone(), next_values))))
            },
        ));
    }
    Some(
        grana_ui::row()
            .gap(8.0)
            .align(Align::Center)
            .children(children)
            .at(rect),
    )
}

fn toolbar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    row: Rect,
) -> Vec<Element<'a, Message>> {
    let sets = state
        .scene
        .objects
        .iter()
        .map(|set| (set.id(), set.name().to_string()))
        .collect::<Vec<_>>();
    let current = state.measure.set();
    let chosen = current
        .filter(|id| sets.iter().any(|(candidate, _)| candidate == id))
        .unwrap_or(sets[0].0);
    let selected = sets.iter().position(|(id, _)| *id == chosen).unwrap_or(0);
    let trackable = state
        .scene
        .objects
        .get(chosen)
        .is_some_and(|object| object.kind().trackable());
    let molecule = state
        .scene
        .objects
        .get(chosen)
        .and_then(|object| object.localization())
        .is_some_and(grana_scene::LocalizationSource::clustered);
    let group = state.measure.group();
    let language = ctx.language();
    let mut options = vec![grana_i18n::common::objects(language).to_string()];
    let mut groups = vec![Group::Object];
    if trackable {
        options.push(grana_i18n::common::tracks(language).to_string());
        groups.push(Group::Track);
    }
    if molecule {
        options.push(grana_i18n::common::molecules(language).to_string());
        groups.push(Group::Molecule);
    }
    options.push(grana_i18n::common::frames(language).to_string());
    groups.push(Group::Timepoint);
    let group_index = groups.iter().position(|value| *value == group).unwrap_or(0);
    let mut items = vec![
        field_label(ctx, grana_i18n::measure::set(language)),
        combo(
            ctx,
            "measure.set",
            148.0,
            selected,
            &sets
                .iter()
                .map(|(_, name)| name.clone())
                .collect::<Vec<_>>(),
            move |index| {
                let id = sets.get(index).map(|(id, _)| *id);
                match id {
                    Some(id) if current != Some(id) => {
                        Message::Command(Command::SetMeasureSet(Some(id)))
                    }
                    _ => Message::Noop,
                }
            },
        ),
    ];
    let group_options = options.iter().map(String::as_str).collect::<Vec<_>>();
    items.push(view::segmented(
        ctx,
        "measure.group",
        &group_options,
        group_index,
        move |index| match groups.get(index) {
            Some(next) if *next != group => Message::Command(Command::SetMeasureGroup(*next)),
            _ => Message::Noop,
        },
    ));
    if group != Group::Object {
        let aggregate = state.measure.aggregate();
        let aggregate_index = Aggregate::ALL
            .iter()
            .position(|value| *value == aggregate)
            .unwrap_or(0);
        let labels = Aggregate::ALL
            .iter()
            .map(|value| aggregate_label(language, *value))
            .collect::<Vec<_>>();
        items.push(combo(
            ctx,
            "measure.aggregate",
            98.0,
            aggregate_index,
            &labels,
            move |index| match Aggregate::ALL.get(index) {
                Some(value) if *value != aggregate => {
                    Message::Command(Command::SetMeasureAggregate(*value))
                }
                _ => Message::Noop,
            },
        ));
    }
    if group == Group::Object {
        let registry = grana_plugin_host::Registry::installed();
        let plugins = registry
            .entries()
            .into_iter()
            .filter(|entry| entry.capabilities().measure)
            .collect::<Vec<_>>();
        if !plugins.is_empty() {
            let current = state
                .measure
                .plugin()
                .map(|(pinned, _)| pinned.name().to_string());
            let selected = current
                .as_ref()
                .and_then(|name| plugins.iter().position(|entry| entry.name() == name))
                .map_or(0, |index| index + 1);
            let mut labels = vec![grana_i18n::common::none(language).to_string()];
            labels.extend(plugins.iter().map(|entry| entry.name().to_string()));
            items.push(field_label(ctx, grana_i18n::measure::plugin(language)));
            items.push(combo(
                ctx,
                "measure.plugin",
                148.0,
                selected,
                &labels,
                move |index| match index {
                    0 => Message::Command(Command::SetMeasurePlugin(None)),
                    _ => match plugins.get(index - 1) {
                        Some(entry) => Message::Command(Command::SetMeasurePlugin(Some((
                            entry.pinned(),
                            entry.defaults(grana_plugin_api::Capability::Measure),
                        )))),
                        None => Message::Noop,
                    },
                },
            ));
        }
    }
    if state.measure.table().is_some() && !matches!(group, Group::Track | Group::Molecule) {
        let scope = state.measure.scope();
        let scope_index = Scope::ALL
            .iter()
            .position(|value| *value == scope)
            .unwrap_or(0);
        items.push(view::segmented(
            ctx,
            "measure.scope",
            &[
                grana_i18n::common::all(language),
                grana_i18n::common::current(language),
            ],
            scope_index,
            move |index| match Scope::ALL.get(index) {
                Some(value) if *value != scope => {
                    Message::Command(Command::SetMeasureScope(*value))
                }
                _ => Message::Noop,
            },
        ));
    }
    let left = grana_ui::row()
        .gap(8.0)
        .align(Align::Center)
        .at(Rect::from_min_size(
            row.min,
            Vec2::new(row.width(), TOOLBAR_HEIGHT),
        ))
        .children(items);
    let labels = MeasureView::ALL
        .iter()
        .copied()
        .map(|value| view_label(language, value))
        .map(String::from)
        .collect::<Vec<_>>();
    let mode = state.measure.view();
    let total = state.measure.total();
    let shown = state.measure.rows().len();
    let caption = if state.scene.region.enabled() {
        grana_i18n::measure::rows_roi(language, shown, total)
    } else {
        grana_i18n::measure::rows(language, shown, total)
    };
    let caption_style = TextStyle::new(
        ctx.theme().font(Level::Caption),
        ctx.theme().palette.on_surface_variant(),
    );
    let caption_width = ctx.measure(&caption, caption_style).x;
    let measured = state.measure.table().is_some();
    let view_label_style = TextStyle::new(
        ctx.theme().label_font(),
        ctx.theme().palette.on_surface_variant(),
    );
    let view_width = if measured { 136.0 } else { 0.0 };
    let view_label_width = if measured {
        ctx.measure(grana_i18n::measure::view(language), view_label_style)
            .x
            + 8.0
    } else {
        0.0
    };
    let icon_count = 2usize;
    let group_gap = ctx.theme().metrics.group_gap();
    let icons_width = icon_count as f32 * 30.0 + (icon_count.saturating_sub(1)) as f32 * group_gap;
    let right_width = view_label_width + view_width + caption_width + icons_width + 24.0;
    let right = Rect::from_min_size(
        Vec2::new((row.max.x - right_width).max(row.min.x), row.min.y),
        Vec2::new(right_width.min(row.width()), TOOLBAR_HEIGHT),
    );
    let mut right_items = Vec::new();
    if measured {
        let index = MeasureView::ALL
            .iter()
            .position(|view| *view == mode)
            .unwrap_or(0);
        right_items.push(field_label(ctx, grana_i18n::measure::view(language)));
        right_items.push(combo(
            ctx,
            "measure.view",
            136.0,
            index,
            &labels,
            move |index| match MeasureView::ALL.get(index) {
                Some(value) if *value != mode => Message::Command(Command::SetMeasureView(*value)),
                _ => Message::Noop,
            },
        ));
    }
    right_items.push(view::caption(ctx, &caption));
    let inner = ctx.theme().metrics.corner_xs();
    let mut icon_group = Vec::with_capacity(icon_count);
    icon_group.push(
        view::icon_button(
            ctx,
            "measure.filter",
            Icon::Filter,
            30.0,
            Role::SurfaceHigh,
            grana_i18n::measure::add_filter(language),
            Message::Command(Command::AddFilter),
        )
        .shaped(Corners::group_horizontal(
            0,
            icon_count,
            Corners::CAPSULE,
            inner,
            false,
        )),
    );
    icon_group.push(
        view::icon_button(
            ctx,
            "measure.columns",
            Icon::Columns,
            30.0,
            Role::SurfaceHigh,
            grana_i18n::measure::choose_columns(language),
            Message::Noop,
        )
        .shaped(Corners::group_horizontal(
            1,
            icon_count,
            Corners::CAPSULE,
            inner,
            false,
        )),
    );
    right_items.push(
        grana_ui::row()
            .gap(group_gap)
            .align(Align::Center)
            .children(icon_group),
    );
    let right_row = grana_ui::row()
        .gap(8.0)
        .align(Align::Center)
        .justify(Align::End)
        .children(right_items);
    let mut children = vec![left, right_row.at(right)];
    children.push(columns_menu(ctx, state));
    children
}

fn columns_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let language = ctx.language();
    let Some(table) = state.measure.table() else {
        return grana_ui::column();
    };
    let visible = state.measure.visible();
    let mut rows = vec![
        grana_ui::widget::menu_row(
            &theme,
            grana_i18n::measure::show_all_columns(language),
            false,
        )
        .named("measure.show.all")
        .press(Message::Command(Command::ShowAllColumns)),
        grana_ui::spacer(8.0),
    ];
    for (index, column) in table.columns().iter().enumerate() {
        let shown = visible.get(index).copied().unwrap_or(false);
        rows.push(
            grana_ui::widget::menu_row(
                &theme,
                &grana_chart::describe::column(language, column),
                shown,
            )
            .key(Key::index("measure.column", index))
            .press(Message::Command(Command::SetColumnVisible {
                index,
                visible: !shown,
            })),
        );
    }
    if state.access.author() && state.measure.set().is_some() {
        rows.push(grana_ui::spacer(8.0));
        rows.push(
            grana_ui::widget::menu_row(&theme, grana_i18n::measure::add_formula(language), false)
                .key(Key::new("measure.formula"))
                .press(Message::BeginFormula),
        );
    }
    grana_ui::popover::popup(Key::new("measure.columns"), 240.0, rows)
}

fn plot_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Vec<Element<'a, Message>> {
    let Some(table) = state.measure.table() else {
        return Vec::new();
    };
    let language = ctx.language();
    let view = state.measure.view();
    let axes = state.measure.axes();
    let options = table
        .columns()
        .iter()
        .enumerate()
        .filter(|(_, column)| view != MeasureView::Trend || !column.is_categorical())
        .map(|(index, column)| (index, grana_chart::describe::column(language, column)))
        .collect::<Vec<_>>();
    let labels = options
        .iter()
        .map(|(_, label)| label.clone())
        .collect::<Vec<_>>();
    let lasso = state.measure.lasso().is_some();
    let gated = match view {
        MeasureView::Ripley | MeasureView::NearestNeighbour | MeasureView::Enrichment => false,
        MeasureView::Trend => state
            .measure
            .filters()
            .iter()
            .any(|filter| filter.column() == axes[0]),
        MeasureView::Distribution => {
            lasso
                || state
                    .measure
                    .filters()
                    .iter()
                    .any(|filter| filter.column() == axes[0])
        }
        _ => {
            lasso
                || state.measure.filters().iter().any(|filter| {
                    filter.column() == axes[0]
                        || (view == MeasureView::Scatter && filter.column() == axes[1])
                })
        }
    };
    let selected_x = options
        .iter()
        .position(|(index, _)| *index == axes[0])
        .unwrap_or(0);
    let selected_y = options
        .iter()
        .position(|(index, _)| *index == axes[1])
        .unwrap_or(0);
    let options_x = options.clone();
    let mut items = Vec::new();
    match view {
        MeasureView::Ripley | MeasureView::NearestNeighbour => {
            items.extend(target_combo(ctx, state));
        }
        MeasureView::Enrichment => items.extend(class_controls(ctx, state)),
        MeasureView::Distribution | MeasureView::Trend => {
            items.push(field_label(ctx, grana_i18n::measure::value(language)));
            items.push(combo(
                ctx,
                "measure.plot.x",
                180.0,
                selected_x,
                &labels,
                move |index| match options_x.get(index) {
                    Some((column, _)) if *column != axes[0] => {
                        Message::Command(Command::SetPlotAxis {
                            axis: PlotAxis::X,
                            column: *column,
                        })
                    }
                    _ => Message::Noop,
                },
            ));
            if view == MeasureView::Distribution {
                let styles = DistributionStyle::ALL
                    .iter()
                    .copied()
                    .map(|style| distribution_style_label(language, style))
                    .collect::<Vec<_>>();
                items.push(field_label(ctx, grana_i18n::measure::style(language)));
                items.push(view::segmented(
                    ctx,
                    "measure.distribution",
                    &styles,
                    state.workspace.distribution_style.index(),
                    Message::SetDistributionStyle,
                ));
            }
        }
        MeasureView::Table | MeasureView::Histogram | MeasureView::Scatter => {
            items.push(field_label(ctx, grana_i18n::measure::x_axis(language)));
            items.push(combo(
                ctx,
                "measure.plot.x",
                180.0,
                selected_x,
                &labels,
                move |index| match options_x.get(index) {
                    Some((column, _)) if *column != axes[0] => {
                        Message::Command(Command::SetPlotAxis {
                            axis: PlotAxis::X,
                            column: *column,
                        })
                    }
                    _ => Message::Noop,
                },
            ));
            if view == MeasureView::Scatter {
                items.push(field_label(ctx, grana_i18n::measure::y_axis(language)));
                items.push(combo(
                    ctx,
                    "measure.plot.y",
                    180.0,
                    selected_y,
                    &labels,
                    move |index| match options.get(index) {
                        Some((column, _)) if *column != axes[1] => {
                            Message::Command(Command::SetPlotAxis {
                                axis: PlotAxis::Y,
                                column: *column,
                            })
                        }
                        _ => Message::Noop,
                    },
                ));
            }
        }
    }
    if gated {
        items.push(
            view::button(
                ctx,
                grana_i18n::measure::clear_gate(language),
                Role::SurfaceHigh,
            )
            .press(Message::ClearGates),
        );
    }
    if items.is_empty() {
        return Vec::new();
    }
    vec![
        grana_ui::row()
            .gap(8.0)
            .align(Align::Center)
            .at(rect)
            .children(items),
    ]
}

fn class_controls<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    if state.measure.group() != Group::Object {
        return Vec::new();
    }
    let Some(set) = state
        .measure
        .set()
        .and_then(|id| state.scene.objects.get(id))
    else {
        return Vec::new();
    };
    let language = ctx.language();
    let names = state
        .scene
        .dataset
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let measurements = set.measurements();
    let categorical = set
        .external_columns()
        .iter()
        .filter(|column| column.is_categorical())
        .map(|column| {
            (
                column.key().to_string(),
                grana_i18n::measure::column(language, column.label()),
            )
        })
        .collect::<Vec<_>>();
    let mut sources = vec![grana_i18n::measure::column(language, "classifier")];
    sources.extend(
        measurements
            .iter()
            .map(|measurement| grana_i18n::measure::column(language, &measurement.label(&names))),
    );
    sources.extend(categorical.iter().map(|(_, label)| label.clone()));
    let grouping = set.grouping().clone();
    let selected = match &grouping {
        Grouping::Threshold(_) => 0,
        Grouping::Quantile(quantile) => measurements
            .iter()
            .position(|measurement| *measurement == quantile.measurement())
            .map_or(0, |index| index + 1),
        Grouping::Category { column } => categorical
            .iter()
            .position(|(key, _)| key == column)
            .map_or(0, |index| measurements.len() + index + 1),
    };
    let id = set.id();
    let class_count = match &grouping {
        Grouping::Threshold(_) | Grouping::Category { .. } => CLASSES_DEFAULT,
        Grouping::Quantile(quantile) => quantile.classes(),
    };
    let mut items = vec![field_label(
        ctx,
        grana_i18n::measure::class_source(language),
    )];
    items.push(combo(
        ctx,
        "measure.class.source",
        168.0,
        selected,
        &sources,
        move |index| match index {
            0 => Message::Command(Command::SetGrouping {
                set: id,
                grouping: Grouping::default(),
            }),
            index if index <= measurements.len() => match measurements
                .get(index - 1)
                .copied()
                .and_then(|measurement| Quantile::new(measurement, class_count))
            {
                Some(quantile) => Message::Command(Command::SetGrouping {
                    set: id,
                    grouping: Grouping::Quantile(quantile),
                }),
                None => Message::Noop,
            },
            index => match categorical.get(index - 1 - measurements.len()) {
                Some((column, _)) => Message::Command(Command::SetGrouping {
                    set: id,
                    grouping: Grouping::Category {
                        column: column.clone(),
                    },
                }),
                None => Message::Noop,
            },
        },
    ));
    if let Grouping::Quantile(quantile) = &grouping {
        let mut counts = CLASSES.to_vec();
        if !counts.contains(&quantile.classes()) {
            counts.push(quantile.classes());
            counts.sort_unstable();
        }
        let labels = counts
            .iter()
            .map(|classes| classes.to_string())
            .collect::<Vec<_>>();
        let selected = counts
            .iter()
            .position(|classes| *classes == quantile.classes())
            .unwrap_or(0);
        let measurement = quantile.measurement();
        items.push(combo(
            ctx,
            "measure.class.count",
            64.0,
            selected,
            &labels,
            move |index| match counts
                .get(index)
                .copied()
                .and_then(|classes| Quantile::new(measurement, classes).map(Grouping::Quantile))
            {
                Some(grouping) => Message::Command(Command::SetGrouping { set: id, grouping }),
                None => Message::Noop,
            },
        ));
    }
    items
}

fn target_combo<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let measured = state.measure.set();
    let mut ids: Vec<Option<ObjectSetId>> = vec![None];
    let mut names = vec![grana_i18n::common::none(language).to_string()];
    for set in state.scene.objects.iter() {
        if Some(set.id()) == measured {
            continue;
        }
        ids.push(Some(set.id()));
        names.push(set.name().to_string());
    }
    if ids.len() < 2 {
        return Vec::new();
    }
    let current = state.measure.target();
    let selected = ids.iter().position(|id| *id == current).unwrap_or(0);
    vec![
        field_label(ctx, grana_i18n::measure::target(language)),
        combo(
            ctx,
            "measure.target",
            148.0,
            selected,
            &names,
            move |index| match ids.get(index) {
                Some(id) if *id != current => Message::Command(Command::SetMeasureTarget(*id)),
                _ => Message::Noop,
            },
        ),
    ]
}

fn filters<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
    top: &mut f32,
) -> Vec<Element<'a, Message>> {
    let mut elements = Vec::new();
    let Some(table) = state.measure.table() else {
        return elements;
    };
    let language = ctx.language();
    let filters = state.measure.filters().to_vec();
    let filtered = !filters.is_empty();
    if filtered || state.measure.lasso().is_some() {
        let row = Rect::from_min_size(
            Vec2::new(rect.min.x, *top + 4.0),
            Vec2::new(rect.width(), 30.0),
        );
        let theme = *ctx.theme();
        let visibility = state.measure.visibility();
        let mut items = vec![
            grana_ui::widget::checkbox(
                &theme,
                grana_i18n::measure::hide_filtered_rows(language),
                visibility,
            )
            .key(Key::new("hide.filtered"))
            .on_toggle(|value| Message::Command(Command::SetMeasureVisibility(value))),
        ];
        if state.access.author() {
            items.push(
                view::button(
                    ctx,
                    grana_i18n::measure::extract_filtered(language),
                    Role::TertiaryContainer,
                )
                .press(Message::Command(Command::ExtractFiltered)),
            );
            items.push(
                view::button(
                    ctx,
                    grana_i18n::measure::delete_excluded(language),
                    Role::Error,
                )
                .press(Message::Command(Command::DeleteFiltered)),
            );
        }
        if !filtered {
            items.remove(0);
        }
        elements.push(
            grana_ui::row()
                .gap(8.0)
                .align(Align::Center)
                .at(row)
                .children(items),
        );
        *top += 34.0;
    }
    let options = table
        .columns()
        .iter()
        .enumerate()
        .map(|(index, column)| (index, grana_chart::describe::column(language, column)))
        .collect::<Vec<_>>();
    let labels = options
        .iter()
        .map(|(_, label)| label.clone())
        .collect::<Vec<_>>();
    let surface = ctx.theme().surface(Role::Card, State::Rest);
    let count = filters.len();
    for (index, filter) in filters.iter().enumerate() {
        let card = Rect::from_min_size(
            Vec2::new(rect.min.x, *top + 4.0),
            Vec2::new(rect.width(), 38.0),
        );
        let remove = Rect::from_center_size(
            Vec2::new(card.max.x - 22.0, card.center().y),
            Vec2::splat(24.0),
        );
        let controls = Rect::from_min_max(
            Vec2::new(card.min.x + 12.0, card.min.y + 4.0),
            Vec2::new(remove.min.x - 8.0, card.max.y - 4.0),
        );
        let theme = *ctx.theme();
        let mut surface = surface;
        surface.corners = Corners::group_vertical(
            index,
            count,
            theme.metrics.corner_lg(),
            theme.metrics.corner_xs(),
            false,
        );
        elements.push(grana_ui::column().at(card).background(surface));
        let selected = options
            .iter()
            .position(|(column, _)| *column == filter.column())
            .unwrap_or(0);
        let column_index = filter.column();
        let categories = table
            .columns()
            .get(column_index)
            .and_then(|column| column.categories())
            .map(<[String]>::to_vec);
        let options_for_combo = options.clone();
        let combo_key = format!("measure.filter.column.{index}");
        let remove_key = format!("measure.filter.remove.{index}");
        let column_combo =
            combo(
                ctx,
                &combo_key,
                180.0,
                selected,
                &labels,
                move |choice| match options_for_combo.get(choice) {
                    Some((column, _)) if *column != column_index => {
                        Message::Command(Command::RetargetFilter {
                            index,
                            column: *column,
                        })
                    }
                    _ => Message::Noop,
                },
            );
        let mut items = vec![
            field_label(ctx, grana_i18n::measure::filter(language)),
            column_combo,
        ];
        let mut popup = None;
        if let Some(categories) = categories {
            let codes = filter
                .codes()
                .map(<[u32]>::to_vec)
                .unwrap_or_else(|| (0..categories.len() as u32).collect());
            let summary = if codes.len() == categories.len() {
                grana_i18n::common::all(language).to_string()
            } else if codes.is_empty() {
                grana_i18n::common::none(language).to_string()
            } else {
                categories
                    .iter()
                    .enumerate()
                    .filter(|(code, _)| codes.binary_search(&(*code as u32)).is_ok())
                    .map(|(_, label)| label.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let category_key = format!("measure.filter.categories.{index}");
            items.push(
                view::button_with(ctx, &summary, Role::SurfaceHigh, Length::Fixed(180.0))
                    .named(&category_key)
                    .press(Message::Noop),
            );
            let mut rows = Vec::with_capacity(categories.len());
            for (code, label) in categories.iter().enumerate() {
                let code = code as u32;
                let active = codes.binary_search(&code).is_ok();
                let mut next = codes.clone();
                match next.binary_search(&code) {
                    Ok(slot) => {
                        next.remove(slot);
                    }
                    Err(slot) => next.insert(slot, code),
                }
                rows.push(
                    grana_ui::widget::menu_row(&theme, label, active)
                        .key(Key::new(format!("measure.filter.category.{index}.{code}")))
                        .press(Message::Command(Command::SetFilter {
                            index,
                            filter: Filter::categories(column_index, next),
                        })),
                );
            }
            popup = Some(grana_ui::popover::popup(
                Key::new(&category_key),
                (categories
                    .iter()
                    .map(|label| label.chars().count())
                    .max()
                    .unwrap_or(0) as f32
                    * 8.0
                    + 96.0)
                    .clamp(180.0, 360.0),
                rows,
            ));
        } else if let Some((minimum, maximum)) = filter.range() {
            let speed = ((maximum - minimum).abs().max(1.0) / 200.0) as f32;
            let minimum_value = grana_ui::widget::drag_value(&theme, minimum as f32, 4)
                .key(Key::index("measure.filter.minimum", index))
                .on_drag_value(speed, move |value| {
                    let low = f64::from(value).min(maximum);
                    if (low - minimum).abs() > f64::EPSILON {
                        Message::Command(Command::SetFilter {
                            index,
                            filter: Filter::new(column_index, low, maximum),
                        })
                    } else {
                        Message::Noop
                    }
                });
            let maximum_value = grana_ui::widget::drag_value(&theme, maximum as f32, 4)
                .key(Key::index("measure.filter.maximum", index))
                .on_drag_value(speed, move |value| {
                    let high = f64::from(value).max(minimum);
                    if (high - maximum).abs() > f64::EPSILON {
                        Message::Command(Command::SetFilter {
                            index,
                            filter: Filter::new(column_index, minimum, high),
                        })
                    } else {
                        Message::Noop
                    }
                });
            items.push(minimum_value);
            items.push(view::caption(ctx, "–"));
            items.push(maximum_value);
        }
        let row = grana_ui::row()
            .gap(6.0)
            .align(Align::Center)
            .at(controls)
            .children(items);
        elements.push(row);
        if let Some(popup) = popup {
            elements.push(popup);
        }
        elements.push(
            view::icon_button(
                ctx,
                &remove_key,
                Icon::Close,
                24.0,
                Role::Standard,
                grana_i18n::measure::remove_filter(language),
                Message::Command(Command::RemoveFilter(index)),
            )
            .at(remove),
        );
        *top += 40.0;
    }
    elements
}

fn table<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let Some(set) = state.measure.set() else {
        return vec![
            view::empty_state(
                ctx,
                Icon::Table,
                grana_i18n::measure::no_set_selected(language),
            )
            .at(rect),
        ];
    };
    let Some(table) = state.measure.table() else {
        return vec![
            if state.measuring {
                view::empty_state(ctx, Icon::Table, grana_i18n::measure::measuring(language))
            } else {
                view::empty_state(
                    ctx,
                    Icon::Table,
                    grana_i18n::measure::no_detection(language),
                )
            }
            .at(rect),
        ];
    };
    if table.rows() == 0 {
        return vec![
            view::empty_state(ctx, Icon::Table, grana_i18n::measure::no_rows(language)).at(rect),
        ];
    }
    let visible = state.measure.visible();
    let columns = table
        .columns()
        .iter()
        .enumerate()
        .filter(|(index, _)| visible.get(*index).copied().unwrap_or(true))
        .map(|(index, column)| (index, column.clone()))
        .collect::<Vec<_>>();
    if columns.is_empty() {
        return vec![
            view::empty_state(
                ctx,
                Icon::Columns,
                grana_i18n::measure::no_visible_columns(language),
            )
            .at(rect),
        ];
    }
    let available = rect.width();
    let widths = column_widths(state, &columns, available - 1.0);
    let total = widths.iter().sum::<f32>();
    let surface = ctx.theme().surface(Role::Card, State::Rest);
    let palette = ctx.theme().palette;
    let theme = *ctx.theme();
    let mut elements = vec![
        grana_ui::canvas(Length::Fill, rect.height())
            .view_static(move |painter, info| {
                painter.surface(info.rect, surface);
            })
            .at(rect),
    ];
    let band = Rect::from_min_size(rect.min, Vec2::new(total, HEADER_HEIGHT));
    elements.push(
        grana_ui::canvas(Length::Fill, HEADER_HEIGHT)
            .view_static(move |painter, info| {
                painter.rect(
                    info.rect,
                    Corners::top(theme.metrics.corner_lg()),
                    palette.surface_container_high(),
                );
            })
            .at(band),
    );
    let mut left = band.min.x;
    let sort = state.measure.sort();
    for ((index, column), width) in columns.iter().zip(widths.iter()) {
        let width = *width;
        let cell =
            Rect::from_min_size(Vec2::new(left, band.min.y), Vec2::new(width, HEADER_HEIGHT));
        let sorted = sort
            .filter(|(current, _)| *current == *index)
            .map(|(_, descending)| descending);
        let label = grana_chart::describe::column(language, column);
        let style = TextStyle::new(
            theme.font(Level::Caption).semibold(),
            if sorted.is_some() {
                palette.primary()
            } else {
                palette.on_surface_variant()
            },
        )
        .aligned(Align::End)
        .truncating();
        let icon_color = palette.primary();
        let arrow = match sorted {
            Some(true) => Some(Icon::ChevronDown),
            Some(false) => Some(Icon::ChevronUp),
            None => None,
        };
        elements.push(
            grana_ui::canvas(Length::Fixed(width), HEADER_HEIGHT)
                .view(
                    (label.clone(), sorted, arrow.is_some()),
                    move |_, painter, info| {
                        if info.hover > 0.01 {
                            painter.rect(
                                info.rect.shrink(2.0),
                                Corners::all(theme.metrics.corner_xs()),
                                palette.on_surface().with_alpha(0.08 * info.hover),
                            );
                        }
                        painter.text_in(
                            Rect::from_min_max(
                                info.rect.min + Vec2::new(8.0, 0.0),
                                Vec2::new(
                                    info.rect.max.x - arrow.map_or(8.0, |_| 18.0),
                                    info.rect.max.y,
                                ),
                            ),
                            &label,
                            style,
                            Align::Center,
                        );
                        if let Some(arrow) = arrow {
                            icon::paint(
                                arrow,
                                painter,
                                Vec2::new(info.rect.max.x - 10.0, info.rect.center().y),
                                14.0,
                                icon_color,
                                IconStyle::REGULAR,
                            );
                        }
                    },
                )
                .at(cell)
                .key(Key::index("measure.head", *index))
                .press(Message::Command(Command::ToggleSort(*index))),
        );
        let grip = Rect::from_min_max(
            Vec2::new(cell.max.x - 3.0, cell.min.y),
            Vec2::new(cell.max.x + 1.0, cell.max.y),
        );
        let grip_key = Key::index("measure.width", *index);
        let column = Key::new(column.key());
        let spare = (available - 1.0 - total).max(0.0);
        let ceiling = (width + spare).max(MIN_COLUMN_WIDTH);
        elements.push(
            grana_ui::canvas(Length::Fixed(4.0), HEADER_HEIGHT)
                .view_static(|_, _| {})
                .at(grip)
                .key(grip_key)
                .cursor(Cursor::ResizeHorizontal)
                .on_drag(Axis::Row, move |delta| {
                    Some(Message::SetColumnWidth {
                        column,
                        width: (width + delta).clamp(MIN_COLUMN_WIDTH, ceiling),
                    })
                }),
        );
        left += width;
    }
    let shown = state.measure.rows().len();
    let body = Rect::from_min_max(
        Vec2::new(rect.min.x, band.max.y),
        Vec2::new(rect.min.x + total.max(1.0), rect.max.y),
    );
    let rows = state.measure.rows();
    let time = state.scene.time();
    let selection = state.scene.selection();
    let font = theme.font(Level::Monospace);
    let on_selected = palette.on_secondary_container();
    let on_row = palette.on_surface();
    let rows_key = Key::new("measure.rows");
    elements.push(
        ctx.scroll(
            rows_key,
            Axis::Column,
            Length::Fill,
            ROW_HEIGHT,
            shown,
            move |window| {
                let mut children = Vec::new();
                for row in window.span() {
                    let Some(index) = state_index(rows, row) else {
                        continue;
                    };
                    let observation = table.observation(index as usize);
                    let selected = matches_selection(selection, set, observation, time);
                    let cells = columns
                        .iter()
                        .zip(widths.iter())
                        .map(|((column_index, column), width)| Cell {
                            width: width.to_bits(),
                            text: state
                                .measure
                                .value(index as usize, *column_index)
                                .and_then(Measured::present)
                                .map_or_else(
                                    || "\u{2014}".to_string(),
                                    |value| column.format(value),
                                ),
                        })
                        .collect::<Vec<_>>();
                    children.push(
                        grana_ui::canvas(Length::Fill, ROW_HEIGHT)
                            .view(
                                Row {
                                    index: row,
                                    selected,
                                    cells,
                                },
                                move |row, painter, info| {
                                    let rect = info.rect;
                                    let body = rect.shrink2(Vec2::new(4.0, 1.0));
                                    if row.selected {
                                        painter.rect(
                                            body,
                                            Corners::all(8.0),
                                            palette.secondary_container(),
                                        );
                                    } else if row.index % 2 == 1 {
                                        painter.rect(
                                            body,
                                            Corners::all(4.0),
                                            Color::white_alpha(0.02),
                                        );
                                    }
                                    if info.hover > 0.01 {
                                        painter.rect(
                                            body,
                                            Corners::all(8.0),
                                            palette.on_surface().with_alpha(0.07 * info.hover),
                                        );
                                    }
                                    let mut left = rect.min.x;
                                    for cell in &row.cells {
                                        let width = f32::from_bits(cell.width);
                                        let area = Rect::from_min_size(
                                            Vec2::new(left, rect.min.y),
                                            Vec2::new(width, ROW_HEIGHT),
                                        );
                                        painter.text_in(
                                            area.shrink2(Vec2::new(8.0, 0.0)),
                                            &cell.text,
                                            TextStyle::new(
                                                font,
                                                if row.selected { on_selected } else { on_row },
                                            )
                                            .aligned(Align::End),
                                            Align::Center,
                                        );
                                        left += width;
                                    }
                                },
                            )
                            .key(Key::index("measure.row", row))
                            .on_pointer(move |pointer| match pointer.phase {
                                grana_ui::Phase::Hover
                                    if pointer.rect.contains(pointer.position) =>
                                {
                                    Some(Message::Preview(Some((set, observation))))
                                }
                                grana_ui::Phase::Up if pointer.rect.contains(pointer.position) => {
                                    Some(Message::Locate(row))
                                }
                                grana_ui::Phase::Leave => Some(Message::Preview(None)),
                                _ => None,
                            }),
                    );
                }
                children
            },
        )
        .at(body),
    );
    elements
}

#[derive(Hash)]
struct Cell {
    width: u32,
    text: String,
}

#[derive(Hash)]
struct Row {
    index: usize,
    selected: bool,
    cells: Vec<Cell>,
}

fn state_index(rows: &[u32], row: usize) -> Option<u32> {
    rows.get(row).copied()
}

fn matches_selection(
    selection: Option<Selection>,
    set: ObjectSetId,
    observation: grana_measure::Observation,
    time: u32,
) -> bool {
    match (observation.time(), observation.object()) {
        (Some(object_time), Some(object)) => {
            selection
                == Some(Selection {
                    set,
                    item: Item::Object(object),
                })
                && time == object_time
        }
        _ => match observation.track() {
            Some(track) => {
                selection
                    == Some(Selection {
                        set,
                        item: Item::Track(track),
                    })
            }
            None => false,
        },
    }
}

fn field_label<'a>(ctx: &mut BuildContext<'_, Message>, text: &str) -> Element<'a, Message> {
    let theme = *ctx.theme();
    grana_ui::text(
        text,
        TextStyle::new(theme.label_font(), theme.palette.on_surface_variant()),
    )
}

fn view_label(language: Language, view: MeasureView) -> &'static str {
    match view {
        MeasureView::Table => grana_i18n::measure::table(language),
        MeasureView::Histogram => grana_i18n::measure::histogram(language),
        MeasureView::Scatter => grana_i18n::measure::scatter(language),
        MeasureView::Distribution => grana_i18n::measure::distribution(language),
        MeasureView::Trend => grana_i18n::measure::trend(language),
        MeasureView::Ripley => grana_i18n::measure::ripley(language),
        MeasureView::NearestNeighbour => grana_i18n::measure::nearest(language),
        MeasureView::Enrichment => grana_i18n::measure::enrichment(language),
    }
}

fn distribution_style_label(language: Language, style: DistributionStyle) -> &'static str {
    match style {
        DistributionStyle::Box => grana_i18n::measure::box_plot(language),
        DistributionStyle::Violin => grana_i18n::measure::violin_plot(language),
    }
}

fn aggregate_label(language: Language, aggregate: Aggregate) -> String {
    if aggregate == Aggregate::MEAN {
        grana_i18n::measure::aggregate_mean(language).to_string()
    } else if aggregate == Aggregate::SUM {
        grana_i18n::measure::aggregate_sum(language).to_string()
    } else if aggregate == Aggregate::MINIMUM {
        grana_i18n::measure::aggregate_minimum(language).to_string()
    } else if aggregate == Aggregate::MAXIMUM {
        grana_i18n::measure::aggregate_maximum(language).to_string()
    } else if aggregate == Aggregate::DEVIATION {
        grana_i18n::measure::aggregate_deviation(language).to_string()
    } else if Aggregate::quantile(50) == Some(aggregate) {
        grana_i18n::measure::aggregate_median(language).to_string()
    } else {
        aggregate.label()
    }
}

fn combo<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    width: f32,
    selected: usize,
    labels: &[String],
    message: impl Fn(usize) -> Message + 'static,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    grana_ui::widget::combo(
        &theme,
        Key::new(key),
        Length::Fixed(width),
        width.max(120.0),
        labels,
        selected,
        message,
    )
}

fn column_widths(state: &View<'_>, columns: &[(usize, Column)], available: f32) -> Vec<f32> {
    let language = state.workspace.language;
    let initial = columns
        .iter()
        .map(|(_, column)| {
            let header = grana_chart::describe::column(language, column)
                .chars()
                .count() as f32
                * 5.9
                + 22.0;
            let value = if let Some(categories) = column.categories() {
                categories
                    .iter()
                    .map(|label| label.chars().count())
                    .max()
                    .unwrap_or(0) as f32
                    * 7.0
                    + 18.0
            } else {
                (f32::from(column.decimals()) + 6.0) * 7.0 + 18.0
            };
            header.max(value).max(MIN_COLUMN_WIDTH)
        })
        .collect::<Vec<_>>();
    let total = initial.iter().sum::<f32>();
    let mut widths: Vec<f32> = if total <= available {
        let extra = (available - total) / columns.len().max(1) as f32;
        initial.iter().map(|width| width + extra).collect()
    } else {
        let scale = available / total;
        initial.iter().map(|width| width * scale).collect()
    };
    for (slot, (_, column)) in columns.iter().enumerate() {
        if let Some(width) = state.workspace.column_widths.get(&Key::new(column.key())) {
            widths[slot] = width.max(MIN_COLUMN_WIDTH);
        }
    }
    let total = widths.iter().sum::<f32>();
    if total > available && total > 0.0 {
        let scale = available / total;
        for width in &mut widths {
            *width *= scale;
        }
    }
    widths
}
