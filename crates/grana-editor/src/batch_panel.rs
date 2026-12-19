use glam::Vec2;
use grana_chart::{Decor, Page, Style};
use grana_i18n::batch::RowState;
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Color, Corners, Cursor, Edges, Element, Icon, IconStyle, Key, Length,
    Level, Phase, Rect, Role, State, TextStyle, icon,
};

use crate::chart::{ComparisonRequest, comparison_chart, group_names, set_names};
use crate::message::Message;
use crate::state::{ComparisonAxis, DistributionStyle, View};
use crate::view;

#[derive(Default)]
pub(crate) struct Chart {
    stamp: Option<u64>,
    page: Option<Page>,
    pub(crate) slots: Vec<(String, String)>,
}

impl Chart {
    pub(crate) fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.stamp.unwrap_or_default()
    }
}

pub(crate) struct Filter<'a> {
    pub metric: Option<&'a str>,
    pub axis: ComparisonAxis,
    pub group: Option<&'a str>,
    pub key: Option<&'a str>,
    pub style: DistributionStyle,
    pub language: grana_i18n::Language,
}

pub(crate) fn prepare(
    chart: &mut Chart,
    view: &grana_session::SessionView<'_>,
    filter: Filter<'_>,
) {
    let Some(batch) = view.batch.as_ref() else {
        *chart = Chart::default();
        return;
    };
    let selected = filter
        .metric
        .and_then(|key| batch.metrics.iter().position(|metric| metric.key() == key))
        .unwrap_or(0);
    let Some(metric) = batch.metrics.get(selected) else {
        *chart = Chart::default();
        return;
    };
    let stamp = stamp(batch, metric, selected, &filter);
    if chart.stamp == Some(stamp) {
        return;
    }
    chart.stamp = Some(stamp);
    match comparison_chart(ComparisonRequest {
        rows: batch.comparison,
        tests: batch.significance,
        interactions: batch.interactions,
        metric,
        index: selected,
        axis: filter.axis,
        group: filter.group,
        key: filter.key,
        style: filter.style,
        language: filter.language,
    }) {
        Some(built) => {
            chart.page = Some(built.page);
            chart.slots = built.slots;
        }
        None => {
            chart.page = None;
            chart.slots.clear();
        }
    }
}

fn stamp(
    batch: &grana_session::BatchView<'_>,
    metric: &grana_session::BatchMetric,
    selected: usize,
    filter: &Filter<'_>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    batch.comparison.hash(&mut hasher);
    batch.significance.hash(&mut hasher);
    batch.interactions.hash(&mut hasher);
    metric.hash(&mut hasher);
    selected.hash(&mut hasher);
    filter.axis.index().hash(&mut hasher);
    filter.group.hash(&mut hasher);
    filter.key.hash(&mut hasher);
    filter.style.index().hash(&mut hasher);
    filter.language.label().hash(&mut hasher);
    hasher.finish()
}

const STAGE_PAD: f32 = 24.0;

pub(crate) fn sidebar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    vec![protocol(ctx, state), output(ctx, state)]
}

pub(crate) fn stage<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    rect: Rect,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let rail_pad = STAGE_PAD + crate::panel::VIEW_RAIL_WIDTH + crate::panel::MARGIN;
    let width = (rect.width() - STAGE_PAD - rail_pad).max(360.0);
    let left_width = 380.0_f32.min((width - 320.0).max(280.0));
    let left = grana_ui::column()
        .width(Length::Fixed(left_width))
        .gap(8.0)
        .children([datasets(ctx, state), sweep(ctx, state)]);
    let right = grana_ui::column()
        .width(Length::Fill)
        .gap(8.0)
        .children([comparison(ctx, state)]);
    let row = grana_ui::row()
        .gap(12.0)
        .align(Align::Start)
        .children([left, right]);
    let column = grana_ui::column()
        .padding(Edges {
            left: STAGE_PAD,
            top: STAGE_PAD,
            right: rail_pad,
            bottom: STAGE_PAD,
        })
        .children([row]);
    let scroll =
        grana_ui::widget::scroll_list(Key::new("batch.scroll"), Length::Fill, None, 0.0, [column])
            .at(rect);
    let surface = grana_ui::Surface::fill(theme.palette.surface_dim());
    Element::new(grana_ui::Layout::column())
        .named("batch.stage")
        .at(rect)
        .background(surface)
        .children([scroll])
}

fn protocol<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let running = state.batch_running();
    let has_protocol = state.batch_protocol().is_some();
    let mut actions = Vec::new();
    let theme = *ctx.theme();
    let language = ctx.language();
    if !running {
        actions.push(
            grana_ui::widget::action_button(
                &theme,
                Icon::Camera,
                grana_i18n::batch::capture(language),
                Role::PrimaryContainer,
            )
            .named("batch.capture")
            .press(Message::Command(Command::CaptureProtocol)),
        );
        actions.push(
            view::button(ctx, grana_i18n::batch::load(language), Role::SurfaceHigh)
                .press(Message::Command(Command::LoadProtocol)),
        );
        actions.push(
            view::button(ctx, grana_i18n::common::save(language), Role::SurfaceHigh)
                .press(Message::Command(Command::SaveProtocol)),
        );
        if has_protocol {
            actions.push(
                view::button(ctx, grana_i18n::common::apply(language), Role::Tonal)
                    .press(Message::Command(Command::ApplyProtocol)),
            );
            if let Some(text) = state.batch_protocol() {
                actions.push(
                    view::button(ctx, grana_i18n::batch::copy(language), Role::Standard)
                        .press(Message::Copy(text.to_string())),
                );
            }
        }
    }
    let row = grana_ui::row()
        .gap(6.0)
        .align(Align::Center)
        .wrap()
        .children(actions);
    let mut children = vec![
        view::card_title(
            ctx,
            Icon::Sliders,
            grana_i18n::batch::protocol(language),
            if has_protocol {
                Some(grana_i18n::batch::ready(language))
            } else {
                None
            },
        ),
        row,
    ];
    if !state.batch_workflow().is_empty() {
        children.push(workflow(ctx, state));
    }
    if let Some(text) = state.batch_protocol() {
        let surface = ctx.theme().surface(Role::Field, State::Rest);
        let style = TextStyle::new(
            ctx.theme().font(Level::Monospace),
            ctx.theme().palette.on_surface_variant(),
        )
        .wrapping();
        let body = grana_ui::text(text, style);
        children.push(
            grana_ui::column()
                .padding(Edges::symmetric(10.0, 6.0))
                .gap(4.0)
                .background(surface)
                .children([body]),
        );
    }
    view::card(ctx, 6.0, children)
}

fn workflow<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let language = ctx.language();
    let running = state.batch_running();
    let theme = *ctx.theme();
    let palette = theme.palette;
    let label_font = theme.font(Level::Label);
    let caption_font = theme.font(Level::Caption);
    let mut rows = Vec::new();
    for step in state.batch_workflow() {
        let kind = match step.kind {
            grana_session::WorkflowKind::Register => grana_i18n::batch::workflow_register(language),
            grana_session::WorkflowKind::Drift => grana_i18n::batch::workflow_drift(language),
            grana_session::WorkflowKind::Channel => grana_i18n::batch::workflow_channel(language),
            grana_session::WorkflowKind::Set => grana_i18n::batch::workflow_set(language),
            grana_session::WorkflowKind::Relation => grana_i18n::batch::workflow_relation(language),
            grana_session::WorkflowKind::Coloc => grana_i18n::batch::workflow_coloc(language),
            grana_session::WorkflowKind::Label => grana_i18n::batch::workflow_label(language),
            grana_session::WorkflowKind::Composition => {
                grana_i18n::batch::workflow_composition(language)
            }
        };
        let id = step.id.clone();
        let enabled = step.enabled;
        let toggle = ctx
            .toggle(enabled)
            .enabled(!running)
            .on_toggle(move |next| {
                if running {
                    Message::Noop
                } else {
                    Message::Command(Command::SetWorkflowStep {
                        step: id.clone(),
                        enabled: next,
                    })
                }
            });
        let heading = grana_ui::row().gap(6.0).align(Align::Center).children([
            grana_ui::text(
                kind.to_string(),
                TextStyle::new(caption_font, palette.on_surface_variant()),
            ),
            grana_ui::text(
                step.name.clone(),
                TextStyle::new(label_font, palette.on_surface()).truncating(),
            )
            .width(Length::Fill),
        ]);
        let detail = grana_ui::text(
            step.detail.clone(),
            TextStyle::new(caption_font, palette.outline()).truncating(),
        );
        let mut block = vec![
            grana_ui::row()
                .gap(8.0)
                .align(Align::Center)
                .width(Length::Fill)
                .children([
                    toggle,
                    grana_ui::column()
                        .gap(1.0)
                        .width(Length::Fill)
                        .children([heading, detail]),
                ]),
        ];
        if !step.parameters.is_empty() {
            let mut fields = Vec::new();
            for parameter in &step.parameters {
                let value = parameter.value;
                let decimals = if parameter.whole || value.fract() == 0.0 {
                    0
                } else {
                    3
                };
                let speed = if parameter.whole {
                    0.2
                } else {
                    ((value.abs() as f32) * 0.05).max(0.01)
                };
                let step_id = step.id.clone();
                let parameter_name = parameter.name.clone();
                let whole = parameter.whole;
                let field = grana_ui::widget::drag_value(&theme, value as f32, decimals)
                    .named(&format!("batch.workflow.{}.{}", step.id, parameter.name))
                    .on_drag_value(speed, move |next| {
                        if running {
                            Message::Noop
                        } else {
                            Message::Command(Command::SetWorkflowParameter {
                                step: step_id.clone(),
                                parameter: parameter_name.clone(),
                                value: if whole {
                                    f64::from(next.round())
                                } else {
                                    f64::from(next)
                                },
                            })
                        }
                    });
                fields.push(grana_ui::row().gap(6.0).align(Align::Center).children([
                    grana_ui::text(
                        parameter.name.clone(),
                        TextStyle::new(caption_font, palette.outline()).truncating(),
                    ),
                    field,
                ]));
            }
            block.push(
                grana_ui::row()
                    .gap(10.0)
                    .wrap()
                    .padding(Edges {
                        left: 44.0,
                        right: 0.0,
                        top: 0.0,
                        bottom: 2.0,
                    })
                    .children(fields),
            );
        }
        rows.push(grana_ui::column().gap(3.0).children(block));
    }
    children_section(
        ctx,
        grana_i18n::batch::workflow(language),
        grana_ui::widget::scroll_list(
            Key::new("batch.workflow"),
            Length::Fixed(168.0),
            None,
            4.0,
            rows,
        ),
    )
}

fn children_section<'a>(
    ctx: &BuildContext<'_, Message>,
    title: &str,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    grana_ui::column().width(Length::Fill).gap(4.0).children([
        grana_ui::text(
            title,
            TextStyle::new(theme.font(Level::Caption), theme.palette.outline()),
        ),
        body,
    ])
}

fn datasets<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let running = state.batch_running();
    let language = ctx.language();
    let count = state.batch_datasets().len();
    let mut children = vec![view::card_title(
        ctx,
        Icon::Folder,
        grana_i18n::batch::datasets(language),
        Some(&grana_i18n::batch::item_count(language, count)),
    )];
    if !state.batch_datasets().is_empty() {
        let theme = *ctx.theme();
        let palette = theme.palette;
        let label_font = theme.font(Level::Label);
        let caption_font = theme.font(Level::Caption);
        let mut rows = Vec::new();
        let reviewable = !running || state.batch_paused();
        for (index, dataset) in state.batch_datasets().iter().enumerate() {
            let tint = state_tint(&dataset.state, &theme);
            let name = dataset.name.clone();
            let label = dataset.state.text(language);
            let detail = dataset.detail.text(language).unwrap_or_default();
            let mut row = grana_ui::canvas(Length::Fill, 32.0)
                .view(
                    (name.clone(), label.clone(), tint),
                    move |_, painter, info| {
                        if info.hover > 0.01 {
                            painter.rect(
                                info.rect,
                                Corners::all(theme.metrics.corner_sm()),
                                palette.on_surface().with_alpha(0.07 * info.hover),
                            );
                        }
                        icon::paint(
                            Icon::Folder,
                            painter,
                            Vec2::new(info.rect.min.x + 13.0, info.rect.center().y),
                            16.0,
                            palette.on_surface_variant(),
                            IconStyle::REGULAR,
                        );
                        painter.text_in(
                            Rect::from_min_max(
                                Vec2::new(info.rect.min.x + 26.0, info.rect.min.y),
                                Vec2::new(info.rect.max.x - 100.0, info.rect.max.y),
                            ),
                            &name,
                            TextStyle::new(label_font, palette.on_surface()).truncating(),
                            Align::Center,
                        );
                        let badge = Rect::from_min_size(
                            Vec2::new(info.rect.max.x - 92.0, info.rect.center().y - 10.0),
                            Vec2::new(92.0, 20.0),
                        );
                        painter.rect(badge, Corners::capsule(), tint.with_alpha(0.18));
                        painter.text_in(
                            badge,
                            &label,
                            TextStyle::new(caption_font, tint).aligned(Align::Center),
                            Align::Center,
                        );
                    },
                )
                .tooltip(&detail);
            if reviewable {
                row = row
                    .press(Message::Command(Command::ReviewBatchDataset(index)))
                    .cursor(Cursor::Pointing);
            }
            rows.push(row);
        }
        children.push(grana_ui::widget::scroll_list(
            Key::new("batch.datasets"),
            Length::Fixed(96.0),
            None,
            0.0,
            rows,
        ));
    }
    let mut actions = Vec::new();
    if !running {
        let theme = *ctx.theme();
        actions.push(
            grana_ui::widget::action_button(
                &theme,
                Icon::Plus,
                grana_i18n::batch::add_folder(language),
                Role::SurfaceHigh,
            )
            .named("batch.add")
            .press(Message::Command(Command::AddBatchDatasets)),
        );
        actions.push(
            grana_ui::widget::action_button(
                &theme,
                Icon::Globe,
                grana_i18n::batch::add_remote(language),
                Role::SurfaceHigh,
            )
            .named("batch.add.remote")
            .press(Message::BeginBatchRemote),
        );
        if !state.batch_datasets().is_empty() {
            actions.push(
                view::button(ctx, grana_i18n::common::clear(language), Role::Standard)
                    .press(Message::Command(Command::ClearBatchDatasets)),
            );
        }
    }
    children.push(ctx.button_group(actions));
    if let Some(index) = state.batch_review() {
        let name = state.batch_datasets().get(index).map_or_else(
            || grana_i18n::batch::dataset_fallback(language).to_string(),
            |dataset| dataset.name.clone(),
        );
        children.push(view::caption(
            ctx,
            &grana_i18n::batch::reviewing(language, &name),
        ));
        let paused = state.batch_paused();
        let ready = state.batch_review_ready() && (!running || paused);
        let corrected = state
            .batch_datasets()
            .get(index)
            .is_some_and(|row| matches!(row.state, RowState::Corrected));
        let theme = *ctx.theme();
        let record = grana_ui::widget::button_enabled(
            &theme,
            grana_i18n::batch::record_correction(language),
            Role::Filled,
            Length::Fill,
            ready,
        )
        .named("batch.correct");
        let record = if ready {
            record.press(Message::Command(Command::RecordBatchCorrection))
        } else {
            record
        };
        let mut buttons = vec![record];
        if corrected && (!running || paused) {
            buttons.push(
                view::button(
                    ctx,
                    grana_i18n::batch::clear_correction(language),
                    Role::SurfaceHigh,
                )
                .press(Message::Command(Command::ClearBatchCorrection)),
            );
        }
        children.push(
            ctx.button_group(buttons)
                .width(Length::Fill)
                .named("batch.correction.actions"),
        );
    }
    view::card(ctx, 6.0, children)
}

fn sweep<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let language = ctx.language();
    let running = state.batch_running();
    let mut children = vec![view::card_title(
        ctx,
        Icon::Sliders,
        grana_i18n::batch::sweep(language),
        None,
    )];
    match state.batch_review() {
        None => children.push(view::caption(ctx, grana_i18n::batch::sweep_hint(language))),
        Some(index) => {
            let assigned = state
                .batch_sweep()
                .get(index)
                .and_then(|detail| detail.clone());
            if let Some(detail) = &assigned {
                children.push(view::caption(ctx, detail));
            }
            if !state.batch_sweep_sets().is_empty() {
                let theme = *ctx.theme();
                let mut rows = Vec::new();
                for set in state.batch_sweep_sets() {
                    for (parameter, value) in &set.parameters {
                        let value = *value;
                        let key = set.key.clone();
                        let name = set.name.clone();
                        let parameter = *parameter;
                        let decimals = if value.fract() == 0.0 { 0 } else { 3 };
                        let speed = (value.abs() as f32 * 0.05).max(0.01);
                        let field = grana_ui::widget::drag_value(&theme, value as f32, decimals)
                            .named("batch.sweep")
                            .on_drag_value(speed, move |next| {
                                if running {
                                    Message::Noop
                                } else {
                                    Message::Command(Command::SweepBatchDataset {
                                        dataset: index,
                                        set: key.clone(),
                                        parameter: parameter.to_string(),
                                        value: f64::from(next),
                                    })
                                }
                            });
                        rows.push(grana_ui::row().gap(8.0).align(Align::Center).children([
                            view::caption(ctx, &format!("{name} · {parameter}")),
                            field,
                        ]));
                    }
                }
                children.push(grana_ui::widget::scroll_list(
                    Key::new("batch.sweep"),
                    Length::Fixed(160.0),
                    None,
                    0.0,
                    rows,
                ));
            }
            if assigned.is_some() && !running {
                let theme = *ctx.theme();
                let clear = grana_ui::widget::button_enabled(
                    &theme,
                    grana_i18n::batch::clear_sweep(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                    true,
                )
                .named("batch.sweep.clear")
                .press(Message::Command(Command::ClearBatchSweep(index)));
                children.push(clear);
            }
        }
    }
    view::card(ctx, 6.0, children)
}

fn output<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let language = ctx.language();
    let mut children = vec![view::card_title(
        ctx,
        Icon::Export,
        grana_i18n::batch::output_execution(language),
        None,
    )];
    if let Some(path) = state.batch_output() {
        let theme = *ctx.theme();
        let look = theme.surface(Role::Field, State::Rest);
        let style = TextStyle::new(
            theme.font(Level::Monospace),
            theme.palette.on_surface_variant(),
        )
        .truncating();
        let path = path.to_string();
        children.push(grana_ui::canvas(Length::Fill, 30.0).view(
            path,
            move |path: &String, painter, info| {
                painter.outlined(info.rect, look.corners, look.fill, look.border);
                painter.text_in(
                    info.rect.shrink2(Vec2::new(10.0, 0.0)),
                    path,
                    style,
                    Align::Center,
                );
            },
        ));
    }
    if !state.batch_running() {
        let theme = *ctx.theme();
        let choose = grana_ui::widget::action_button(
            &theme,
            Icon::Folder,
            grana_i18n::batch::choose_folder(language),
            Role::SurfaceHigh,
        )
        .named("batch.output")
        .press(Message::Command(Command::ChooseBatchOutput));
        let open = view::button(ctx, grana_i18n::batch::open_run(language), Role::Standard)
            .named("batch.open")
            .press(Message::Command(Command::OpenBatchRun));
        children.push(ctx.button_group([choose, open]));
        let jobs = state.batch_jobs();
        let workers = grana_ui::widget::drag_value(&theme, jobs as f32, 0)
            .named("batch.jobs")
            .on_drag_value(0.15, move |value| {
                let next = (value.round() as i64).clamp(1, 16) as u32;
                if next as usize != jobs {
                    Message::Command(Command::SetBatchJobs(next))
                } else {
                    Message::Noop
                }
            });
        let workers = grana_ui::row().gap(8.0).align(Align::Center).children([
            workers,
            view::caption(ctx, &grana_i18n::batch::concurrent(language, jobs)),
        ]);
        children.push(view::form_row(
            ctx,
            grana_i18n::batch::workers(language),
            workers,
        ));
        children.push(view::toggle_row(
            ctx,
            "batch.project",
            grana_i18n::batch::save_project(language),
            state.batch_project(),
            Command::SetBatchProject,
        ));
        children.push(view::toggle_row(
            ctx,
            "batch.channels",
            grana_i18n::batch::export_channels(language),
            state.batch_channels(),
            Command::SetBatchChannels,
        ));
        children.push(view::toggle_row(
            ctx,
            "batch.movies",
            grana_i18n::batch::export_movies(language),
            state.batch_movies(),
            Command::SetBatchMovies,
        ));
        children.push(view::toggle_row(
            ctx,
            "batch.sequences",
            grana_i18n::batch::export_sequences(language),
            state.batch_sequences(),
            Command::SetBatchSequences,
        ));
    }
    if state.batch_running() {
        let paused = state.batch_paused();
        let mut actions = vec![
            view::loading(ctx),
            view::caption(
                ctx,
                if paused {
                    grana_i18n::batch::paused(language)
                } else {
                    grana_i18n::batch::running_protocol(language)
                },
            ),
        ];
        if paused {
            let theme = *ctx.theme();
            actions.push(
                grana_ui::widget::action_button(
                    &theme,
                    Icon::Play,
                    grana_i18n::batch::resume(language),
                    Role::Filled,
                )
                .named("batch.resume")
                .press(Message::Command(Command::ResumeBatch)),
            );
        } else {
            let theme = *ctx.theme();
            actions.push(
                grana_ui::widget::action_button(
                    &theme,
                    Icon::Pause,
                    grana_i18n::batch::pause(language),
                    Role::SurfaceHigh,
                )
                .named("batch.pause")
                .press(Message::Command(Command::PauseBatch)),
            );
        }
        actions.push(
            view::button(ctx, grana_i18n::common::cancel(language), Role::Error)
                .press(Message::Command(Command::CancelBatch)),
        );
        children.push(
            grana_ui::row()
                .gap(8.0)
                .align(Align::Center)
                .children(actions),
        );
    } else {
        let ready = state.batch_protocol().is_some()
            && !state.batch_datasets().is_empty()
            && state.batch_output().is_some();
        let theme = *ctx.theme();
        let run = grana_ui::widget::button_enabled(
            &theme,
            grana_i18n::batch::run_batch(language),
            Role::Filled,
            Length::Fill,
            ready,
        )
        .named("batch.run");
        children.push(if ready {
            run.press(Message::Command(Command::RunBatch))
        } else {
            run
        });
    }
    if let Some(message) = state.batch_message() {
        let style = TextStyle::new(
            ctx.theme().font(Level::Caption),
            ctx.theme().palette.error(),
        )
        .wrapping();
        children.push(grana_ui::text(message.text(language), style));
    }
    view::card(ctx, 7.0, children)
}

const CHART_HEIGHT: f32 = 214.0;

fn comparison<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let rows = state.batch_comparison();
    let significant = state
        .batch_significance()
        .iter()
        .filter(|test| test.frame.is_none() && test.significant())
        .count();
    let tests = state
        .batch_significance()
        .iter()
        .filter(|test| test.frame.is_none())
        .count();
    let note = (!rows.is_empty()).then(|| {
        if tests == 0 {
            grana_i18n::batch::no_group_test(language).to_string()
        } else {
            grana_i18n::batch::significant(language, significant, tests)
        }
    });
    let mut children = vec![view::card_title(
        ctx,
        Icon::Table,
        grana_i18n::batch::comparison(language),
        note.as_deref(),
    )];
    if rows.is_empty() {
        children.push(view::weak(ctx, grana_i18n::batch::no_samples(language)));
        return view::card(ctx, 6.0, children);
    }
    let metrics = state.batch_metrics();
    let selected = state
        .workspace
        .comparison_metric
        .as_ref()
        .and_then(|key| metrics.iter().position(|metric| metric.key() == key))
        .unwrap_or(0);
    let Some(metric) = metrics.get(selected) else {
        return view::card(ctx, 6.0, children);
    };
    let axis = state.workspace.comparison_axis;
    let choices = metrics
        .iter()
        .map(|metric| (metric.key().to_string(), metric_label(language, metric)))
        .collect::<Vec<_>>();
    let axes = [
        grana_i18n::batch::conditions(language),
        grana_i18n::batch::frames(language),
    ];
    children.push(grana_ui::row().gap(8.0).align(Align::Center).children([
        view::segmented(
            ctx,
            "comparison.axis",
            &axes,
            usize::from(axis.index()),
            Message::SetComparisonAxis,
        ),
        crate::inspector::combo(
            ctx,
            "comparison.metric",
            Length::Fixed(180.0),
            240.0,
            &choices,
            Some(metric.key().to_string()),
            Message::SetComparisonMetric,
        ),
    ]));
    let groups = group_names(rows);
    let group = state
        .workspace
        .comparison_group
        .clone()
        .filter(|group| groups.contains(group));
    if groups.len() > 1 {
        let mut items = vec![(None, grana_i18n::batch::all_groups(language).to_string())];
        items.extend(
            groups
                .iter()
                .map(|group| (Some(group.clone()), group.clone())),
        );
        let group_combo = crate::inspector::combo(
            ctx,
            "comparison.group",
            Length::Fill,
            220.0,
            &items,
            Some(group.clone()),
            Message::SetComparisonGroup,
        );
        children.push(view::form_row(
            ctx,
            grana_i18n::batch::group(language),
            group_combo,
        ));
    }
    let sets = set_names(rows, group.as_deref());
    let key = state
        .workspace
        .comparison_key
        .clone()
        .filter(|key| sets.iter().any(|(other, _)| other == key));
    if sets.len() > 1 {
        let mut items = vec![(None, grana_i18n::batch::all_sets(language).to_string())];
        items.extend(sets.iter().cloned().map(|(key, name)| (Some(key), name)));
        let set_combo = crate::inspector::combo(
            ctx,
            "comparison.set",
            Length::Fill,
            220.0,
            &items,
            Some(key.clone()),
            Message::SetComparisonKey,
        );
        children.push(view::form_row(
            ctx,
            grana_i18n::batch::set(language),
            set_combo,
        ));
    }
    let visible = rows
        .iter()
        .filter(|row| group.as_ref().is_none_or(|group| group == &row.group))
        .filter(|row| key.as_ref().is_none_or(|key| key == &row.key))
        .collect::<Vec<_>>();
    if visible.is_empty() {
        children.push(view::weak(ctx, grana_i18n::batch::filter_empty(language)));
        return view::card(ctx, 6.0, children);
    }
    let Some(page) = state.workspace.batch_chart.page() else {
        children.push(view::weak(ctx, grana_i18n::batch::filter_empty(language)));
        return view::card(ctx, 6.0, children);
    };
    let style = Style::card(ctx.theme(), page.distribution()).with_language(ctx.language());
    let pointer = ctx.pointer();
    let count = state.workspace.batch_chart.slots.len();
    let digest = state.workspace.batch_chart.stamp();
    let canvas = grana_ui::canvas(Length::Fill, CHART_HEIGHT)
        .view(digest, move |_, painter, info| {
            let decor = Decor {
                pointer: info.rect.contains(pointer).then_some(pointer),
                ..Decor::default()
            };
            page.paint(painter, info.rect, &style, &decor);
        })
        .key(Key::new("comparison.chart"))
        .cursor(Cursor::Crosshair)
        .on_pointer(move |pointer| {
            if pointer.phase != Phase::Up || !pointer.rect.contains(pointer.position) || count == 0
            {
                return None;
            }
            let frame = style.metrics.frame(pointer.rect);
            let index = grana_chart::group_at(frame, count, pointer.position)?;
            Some(Message::ToggleComparisonDetail(index))
        });
    children.push(canvas);
    let open = state
        .workspace
        .comparison_open
        .as_ref()
        .and_then(|(group, key)| {
            visible
                .iter()
                .find(|row| &row.group == group && &row.key == key)
                .copied()
        });
    if let Some(row) = open {
        children.extend(detail(ctx, state, row, metric, selected));
    }
    view::card(ctx, 6.0, children)
}

fn detail<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    row: &grana_session::BatchComparison,
    metric: &grana_session::BatchMetric,
    index: usize,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let theme = *ctx.theme();
    let palette = theme.palette;
    let tests = state
        .batch_significance()
        .iter()
        .filter(|test| test.frame.is_none())
        .filter(|test| test.key == row.key && &test.metric == metric && test.involves(&row.group))
        .collect::<Vec<_>>();
    let best = tests.iter().map(|test| test.adjusted).fold(1.0, f64::min);
    let mut readout = match (row.value(index), row.deviation(index)) {
        (Some(mean), Some(deviation)) => grana_i18n::batch::value_deviation(
            language,
            &title(row),
            &metric.format(mean),
            &metric.format(deviation),
        ),
        (Some(mean), None) => {
            grana_i18n::batch::value_mean(language, &title(row), &metric.format(mean))
        }
        (None, _) => grana_i18n::batch::value_missing(language, &title(row)),
    };
    readout.push_str(&grana_i18n::batch::objects_in_images(
        language,
        row.objects,
        row.images,
    ));
    if best < 0.05 {
        readout.push_str(&grana_i18n::batch::q_value(
            language,
            best,
            grana_measure::stars(best),
        ));
    }
    let mut parts = vec![
        grana_ui::text(
            readout,
            TextStyle::new(theme.font(Level::Label), palette.on_surface()).wrapping(),
        ),
        grana_ui::text(
            sample_line(language, row, metric, index),
            TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()).wrapping(),
        ),
    ];
    if !tests.is_empty() {
        parts.push(grana_ui::text(
            test_line(language, &row.group, &tests),
            TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant()).wrapping(),
        ));
    }
    parts
}

fn title(row: &grana_session::BatchComparison) -> String {
    format!("{} · {}", row.group, row.name)
}

fn sample_line(
    language: grana_i18n::Language,
    row: &grana_session::BatchComparison,
    metric: &grana_session::BatchMetric,
    index: usize,
) -> String {
    const LIMIT: usize = 12;
    if row.samples.is_empty() {
        return grana_i18n::batch::no_samples(language).to_string();
    }
    let mut parts = row
        .samples
        .iter()
        .take(LIMIT)
        .map(|sample| match sample.values.get(index).copied().flatten() {
            Some(value) => grana_i18n::batch::sample_value(
                language,
                &sample.dataset,
                &metric.format(value.mean()),
                sample.objects,
            ),
            None => grana_i18n::batch::sample_missing(language, &sample.dataset),
        })
        .collect::<Vec<_>>();
    if row.samples.len() > LIMIT {
        parts.push(grana_i18n::batch::more_samples(
            language,
            row.samples.len() - LIMIT,
        ));
    }
    parts.join("   ·   ")
}

fn test_line(
    language: grana_i18n::Language,
    group: &str,
    tests: &[&grana_session::BatchSignificance],
) -> String {
    tests
        .iter()
        .map(|test| grana_session::significance_test(language, group, test))
        .collect::<Vec<_>>()
        .join("   ·   ")
}

fn metric_label(language: grana_i18n::Language, metric: &grana_session::BatchMetric) -> String {
    let translated = grana_i18n::measure::column(language, metric.name());
    let mut characters = translated.chars();
    let name = characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + characters.as_str()
    });
    match metric.unit().suffix() {
        "" => name,
        unit => format!("{name} ({unit})"),
    }
}

fn state_tint(state: &RowState, theme: &grana_ui::Theme) -> Color {
    match state {
        RowState::Complete { .. } => theme.palette.success(),
        RowState::Corrected => theme.palette.warning(),
        RowState::Failed | RowState::Unreadable => theme.palette.error(),
        RowState::Cancelled => theme.palette.outline(),
        RowState::Started | RowState::Running(_) => theme.palette.tertiary(),
        RowState::Queued => theme.palette.on_surface_variant(),
    }
}
