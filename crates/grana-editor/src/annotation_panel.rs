use glam::Vec2;
use grana_i18n::Language;
use grana_scene::{Annotation, AnnotationId, AnnotationTag, POINT_REACH_VOXELS, PointSample};
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Corners, Element, Icon, IconStyle, Key, Length, Level, Rect, Role,
    TextStyle, icon,
};

use crate::message::Message;
use crate::state::{AnnotationTool, View};
use crate::view;

const ROW_HEIGHT: f32 = 34.0;
const ROW_PAD: f32 = 4.0;
const VISIBLE_ROWS: usize = 12;
const POINT_HEADER: f32 = 15.0;
const POINT_ROW: f32 = 17.0;
const POINT_COLUMN: f32 = 44.0;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    if !state.access.author() {
        return list_card(ctx, state);
    }
    let mut left_cards = vec![tools_card(ctx, state)];
    if let Some(path) = path_card(ctx, state) {
        left_cards.push(path);
    }
    if let Some(text) = text_card(ctx, state) {
        left_cards.push(text);
    }
    if let Some(measurement) = measurement_card(ctx, state) {
        left_cards.push(measurement);
    }
    if let Some(selected) = selected_card(ctx, state) {
        left_cards.push(selected);
    }
    left_cards.push(region_card(ctx, state));
    let left = grana_ui::column()
        .width(Length::Fixed(316.0))
        .gap(8.0)
        .children(left_cards);
    let mut side_cards = Vec::new();
    if let Some(profile) = profile_card(ctx, state) {
        side_cards.push(profile);
    }
    if let Some(kymograph) = kymograph_card(ctx, state) {
        side_cards.push(kymograph);
    }
    let right = match side_cards.is_empty() {
        true => list_card(ctx, state).width(Length::Fill),
        false => {
            let side = grana_ui::column()
                .width(Length::Fill)
                .gap(12.0)
                .children(side_cards);
            grana_ui::row()
                .width(Length::Fill)
                .gap(12.0)
                .align(Align::Start)
                .children([list_card(ctx, state).width(Length::Fill), side])
        }
    };
    grana_ui::row()
        .gap(12.0)
        .align(Align::Start)
        .width(Length::Fill)
        .children([left, right])
}

fn tools_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let active = state.workspace.annotation_tool;
    let placed = grana_i18n::annotation::placed(language, state.scene.annotations.len());
    let title = view::card_title(
        ctx,
        Icon::Target,
        grana_i18n::annotation::measure(language),
        Some(&placed),
    );
    let mut buttons = Vec::with_capacity(AnnotationTool::ALL.len());
    for tool in AnnotationTool::ALL {
        let active = active == Some(tool);
        let role = if active {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        };
        let button = view::button_with(ctx, tool.name(ctx.language()), role, Length::Fill)
            .key(Key::index("annotation.tool", tool.index()))
            .press(Message::SetAnnotationTool(if active {
                None
            } else {
                Some(tool)
            }));
        buttons.push(button);
    }
    let buttons = ctx.button_group_grid(4, buttons);
    view::card(ctx, 8.0, vec![title, buttons])
}

fn list_card<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let scene = state.scene;
    let language = ctx.language();
    let detail = grana_i18n::annotation::placed(language, scene.annotations.len());
    let title = view::card_title(
        ctx,
        Icon::Grid,
        grana_i18n::annotation::annotations(language),
        Some(&detail),
    );
    let mut children = vec![title];
    if scene.annotations.is_empty() {
        children.push(view::weak(
            ctx,
            grana_i18n::annotation::nothing_measured(language),
        ));
        return view::card(ctx, 8.0, children);
    }
    let count = scene.annotations.len();
    let group_gap = ctx.theme().metrics.group_gap();
    let index_key = Key::new("annotation.rows");
    let window = ctx.window(index_key, ROW_HEIGHT + group_gap, count);
    let shown = window.last - window.first;
    let height = (shown as f32 * ROW_HEIGHT + shown.saturating_sub(1) as f32 * group_gap)
        .min(VISIBLE_ROWS as f32 * (ROW_HEIGHT + group_gap));
    let mut rows = Vec::with_capacity(shown + 2);
    if window.first > 0 {
        rows.push(grana_ui::spacer(
            window.first as f32 * (ROW_HEIGHT + group_gap) - group_gap,
        ));
    }
    for position in window.span() {
        let Some(id) = scene.annotations.id_at(position) else {
            continue;
        };
        rows.push(row(ctx, state, id, position, count));
    }
    if window.last < count {
        rows.push(grana_ui::spacer(
            (count - window.last) as f32 * (ROW_HEIGHT + group_gap) - group_gap,
        ));
    }
    let content = count as f32 * ROW_HEIGHT + count.saturating_sub(1) as f32 * group_gap;
    children.push(grana_ui::widget::scroll_list(
        index_key,
        Length::Fixed(height),
        Some(content),
        group_gap,
        rows,
    ));
    if !state.access.author() {
        return view::card(ctx, 8.0, children);
    }
    let selected = scene.annotations.selected();
    let remove = view::button_with(
        ctx,
        grana_i18n::common::remove(language),
        Role::SurfaceHigh,
        Length::Fixed(120.0),
    )
    .named("annotation.remove.selected")
    .press(match selected {
        Some(id) => Message::Command(Command::RemoveAnnotation(id)),
        None => Message::Noop,
    });
    let clear = view::button_with(
        ctx,
        grana_i18n::annotation::remove_all(language),
        Role::Error,
        Length::Fixed(120.0),
    )
    .named("annotation.clear")
    .press(Message::Command(Command::ClearAnnotations));
    let actions = ctx.button_group([remove, clear]);
    children.push(
        grana_ui::row()
            .justify(Align::End)
            .width(Length::Fill)
            .children([actions]),
    );
    view::card(ctx, 8.0, children)
}

fn row<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: AnnotationId,
    position: usize,
    count: usize,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let annotation = state
        .scene
        .annotations
        .get(id)
        .expect("the annotation row names an annotation");
    let selected = state.scene.annotations.selected() == Some(id);
    let visible = annotation.visible();
    let name = annotation.name().to_string();
    let kind = annotation.kind();
    let placement = scope(state, language, annotation.frame());
    let detail = match kind.tag() {
        AnnotationTag::Point => match point_mean(state, annotation) {
            Some(mean) => grana_i18n::annotation::point_sample_detail(language, &placement, &mean),
            None => grana_i18n::annotation::point_detail(language, &placement),
        },
        AnnotationTag::Distance => grana_i18n::annotation::distance_detail(
            language,
            &grana_figure::value(
                kind.length().unwrap_or(0.0),
                grana_measure::Unit::length(state.scene.space()),
                2,
            ),
            &placement,
        ),
        AnnotationTag::Angle => grana_i18n::annotation::distance_detail(
            language,
            &format!("{:.1}°", kind.degrees().unwrap_or(0.0)),
            &placement,
        ),
        AnnotationTag::Polyline => grana_i18n::annotation::distance_detail(
            language,
            &grana_figure::value(
                kind.length().unwrap_or(0.0),
                grana_measure::Unit::length(state.scene.space()),
                2,
            ),
            &placement,
        ),
        AnnotationTag::Contour => grana_i18n::annotation::contour_detail(
            language,
            &grana_figure::value(
                kind.length().unwrap_or(0.0),
                grana_measure::Unit::length(state.scene.space()),
                2,
            ),
            &grana_figure::value(
                kind.area().unwrap_or(0.0),
                grana_measure::Unit::area(state.scene.space()),
                2,
            ),
            &placement,
        ),
        AnnotationTag::Text => grana_i18n::annotation::text_detail(language, &placement),
    };
    let font = if selected {
        theme.font(Level::Title)
    } else {
        theme.font(Level::Body).medium()
    };
    let corners = Corners::group_vertical(
        position,
        count,
        theme.metrics.corner_md(),
        theme.metrics.corner_xs(),
        selected,
    );
    let measured = matches!(
        kind.tag(),
        AnnotationTag::Distance
            | AnnotationTag::Angle
            | AnnotationTag::Polyline
            | AnnotationTag::Contour
    );
    let body = grana_ui::canvas(Length::Fill, ROW_HEIGHT)
        .view(
            (selected, measured, corners, name.clone(), detail.clone()),
            move |_, painter, info| {
                let rect = info.rect;
                let hovered = info.hover.max(info.press);
                let fill = if selected {
                    palette.secondary_container()
                } else {
                    palette
                        .surface_container_high()
                        .lerp(palette.surface_container_highest(), hovered)
                };
                painter.rect(rect, corners, fill);
                let fg = if selected {
                    palette.on_secondary_container()
                } else {
                    palette.on_surface()
                };
                icon::paint(
                    match kind.tag() {
                        AnnotationTag::Point => Icon::Target,
                        AnnotationTag::Distance
                        | AnnotationTag::Angle
                        | AnnotationTag::Polyline
                        | AnnotationTag::Contour => Icon::Ruler,
                        AnnotationTag::Text => Icon::Pencil,
                    },
                    painter,
                    Vec2::new(rect.min.x + 15.0, rect.center().y),
                    16.0,
                    if selected {
                        palette.on_secondary_container()
                    } else {
                        palette.primary()
                    },
                    IconStyle::REGULAR,
                );
                painter.text_in(
                    Rect::from_min_max(
                        Vec2::new(rect.min.x + 28.0, rect.min.y),
                        Vec2::new(rect.max.x - 84.0, rect.max.y),
                    ),
                    &name,
                    TextStyle::new(font, fg).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    Rect::from_min_max(
                        Vec2::new(rect.max.x - 160.0, rect.min.y),
                        Vec2::new(rect.max.x - 10.0, rect.max.y),
                    ),
                    &detail,
                    TextStyle::new(
                        theme.font(Level::Caption),
                        if selected {
                            palette.on_secondary_container().with_alpha(0.82)
                        } else {
                            palette.on_surface_variant()
                        },
                    )
                    .aligned(Align::End)
                    .truncating(),
                    Align::Center,
                );
            },
        )
        .key(Key::index("annotation.row", position))
        .press(Message::Command(Command::SelectAnnotation(Some(id))))
        .focus_ring(corners);
    let eye = view::icon_button(
        ctx,
        "annotation.visible",
        if visible { Icon::Eye } else { Icon::EyeOff },
        28.0,
        if visible { Role::Tonal } else { Role::Standard },
        if visible {
            grana_i18n::annotation::hide(language)
        } else {
            grana_i18n::annotation::show(language)
        },
        Message::Command(Command::SetAnnotationVisible {
            id,
            visible: !visible,
        }),
    )
    .key(Key::index("annotation.visible", position));
    grana_ui::row()
        .gap(ROW_PAD)
        .align(Align::Center)
        .width(Length::Fill)
        .children([eye, body])
}

fn scope(state: &View<'_>, language: Language, frame: Option<u32>) -> String {
    if state.scene.frame_count() <= 1 {
        return grana_i18n::annotation::single_frame_scope(language).to_string();
    }
    match frame {
        Some(frame) => {
            grana_i18n::annotation::frame_scope(language, frame + 1, state.scene.frame_count())
        }
        None => grana_i18n::annotation::every_frame_scope(language).to_string(),
    }
}

fn selected_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    if state.scene.frame_count() <= 1 {
        return None;
    }
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    let language = ctx.language();
    let time = state.scene.time();
    let every = annotation.frame().is_none();
    let title = view::card_title(
        ctx,
        Icon::Clock,
        grana_i18n::common::time(language),
        Some(annotation.name()),
    );
    let toggle = view::toggle_row(
        ctx,
        "annotation.every_frame",
        grana_i18n::annotation::on_every_frame(language),
        every,
        move |every| Command::SetAnnotationFrame {
            id,
            frame: (!every).then_some(time),
        },
    );
    Some(view::card(ctx, 6.0, vec![title, toggle]))
}

fn text_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    if annotation.kind().tag() != AnnotationTag::Text {
        return None;
    }
    let language = ctx.language();
    let theme = *ctx.theme();
    let name = annotation.name().to_string();
    let title = view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::annotation::annotation_text(language),
        Some(annotation.name()),
    );
    let style = TextStyle::new(theme.font(Level::Body), theme.palette.on_surface());
    let field = grana_ui::widget::text_field(&name, style, 300.0, false)
        .key(Key::index("annotation.text", 0))
        .select_all()
        .enabled(state.access.author())
        .on_commit(move |text: &str| {
            Message::Command(Command::RenameAnnotation {
                id,
                name: text.to_string(),
            })
        });
    Some(view::card(ctx, 6.0, vec![title, field]))
}

fn path_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    let kind = annotation.kind();
    let tag = kind.tag();
    if !matches!(tag, AnnotationTag::Polyline | AnnotationTag::Contour) {
        return None;
    }
    let language = ctx.language();
    let space = state.scene.space();
    let title = view::card_title(ctx, Icon::Ruler, annotation.name(), None);
    let mut children = vec![title];
    match tag {
        AnnotationTag::Polyline => {
            children.push(view::labelled(
                ctx,
                grana_i18n::annotation::path_length(language),
                &grana_figure::value(
                    kind.length().unwrap_or(0.0),
                    grana_measure::Unit::length(space),
                    2,
                ),
            ));
        }
        AnnotationTag::Contour => {
            children.push(view::labelled(
                ctx,
                grana_i18n::annotation::perimeter(language),
                &grana_figure::value(
                    kind.length().unwrap_or(0.0),
                    grana_measure::Unit::length(space),
                    2,
                ),
            ));
            children.push(view::labelled(
                ctx,
                grana_i18n::annotation::area(language),
                &grana_figure::value(
                    kind.area().unwrap_or(0.0),
                    grana_measure::Unit::area(space),
                    2,
                ),
            ));
        }
        _ => {}
    }
    children.push(view::labelled(
        ctx,
        grana_i18n::annotation::vertices(language),
        &kind
            .vertices()
            .map_or(0, |vertices| vertices.len())
            .to_string(),
    ));
    Some(view::card(ctx, 8.0, children))
}

fn profile_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    if annotation.kind().tag() != AnnotationTag::Distance {
        return None;
    }
    let language = ctx.language();
    let profile = annotation.profile();
    let stale = profile.is_some_and(|profile| {
        profile.context() != state.scene.sampling_context(profile.context().frame())
    });
    let detail = profile.map(|profile| {
        let scope = grana_i18n::annotation::frame_scope(
            language,
            profile.context().frame() + 1,
            state.scene.frame_count(),
        );
        format!(
            "{scope} · {}",
            grana_i18n::annotation::profile_detail(
                language,
                profile.samples().len(),
                profile.names().len(),
            )
        )
    });
    let title = view::card_title(
        ctx,
        Icon::Channel,
        grana_i18n::annotation::intensity_profile(language),
        detail.as_deref(),
    );
    let mut children = vec![title];
    if let Some(profile) = profile {
        let tints = state
            .scene
            .dataset
            .channels()
            .iter()
            .map(|channel| channel.tint())
            .collect::<Vec<_>>();
        let unit = grana_measure::Unit::length(state.scene.space()).suffix();
        let heading = grana_chart::Heading::new(
            String::new(),
            grana_i18n::annotation::profile_axis(language),
            grana_i18n::annotation::profile_offset(language, unit),
        )
        .with_summary(grana_i18n::annotation::profile_span(
            language,
            profile.length(),
            unit,
            profile.spacing(),
        ))
        .with_language(language);
        let page = grana_chart::Page::Series(Box::new(grana_chart::SeriesPage::of_profile(
            profile,
            &tints,
            heading,
            grana_chart::DistributionStyle::Box,
        )));
        let theme = *ctx.theme();
        let style = grana_chart::Style::card(&theme, grana_chart::DistributionStyle::Box)
            .with_language(language);
        let digest = profile.samples().iter().fold(0u64, |hash, sample| {
            let mut hash = hash.rotate_left(9) ^ u64::from(sample.offset().to_bits());
            for value in sample.values() {
                hash = hash.rotate_left(7) ^ u64::from(value.to_bits());
            }
            hash
        });
        let chart = grana_ui::canvas(Length::Fill, 148.0).view(digest, move |_, painter, info| {
            page.paint(painter, info.rect, &style, &grana_chart::Decor::default());
        });
        children.push(chart);
    }
    if stale {
        children.push(view::weak(
            ctx,
            grana_i18n::annotation::stale_sample(language),
        ));
    }
    let label = if profile.is_some() {
        grana_i18n::annotation::resample(language)
    } else {
        grana_i18n::annotation::sample_profile(language)
    };
    children.push(
        view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
            .named("annotation.profile.sample")
            .press(Message::Command(Command::SampleProfile { id })),
    );
    Some(view::card(ctx, 8.0, children))
}

fn kymograph_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    if annotation.kind().tag() != AnnotationTag::Distance {
        return None;
    }
    let language = ctx.language();
    let kymograph = annotation.kymograph();
    let stale = kymograph.is_some_and(|kymograph| {
        (0..kymograph.frame_count())
            .any(|time| kymograph.context(time) != Some(state.scene.sampling_context(time as u32)))
    });
    let detail = kymograph.map(|kymograph| {
        grana_i18n::annotation::kymograph_detail(
            language,
            kymograph.frame_count(),
            kymograph.sample_count(),
            kymograph.names().len(),
        )
    });
    let title = view::card_title(
        ctx,
        Icon::Clock,
        grana_i18n::annotation::kymograph(language),
        detail.as_deref(),
    );
    let mut children = vec![title];
    if let Some(kymograph) = kymograph {
        let base = state.scene.base_channels().max(1);
        let channel = state.scene.selected.min(base - 1);
        let info = &state.scene.dataset.channels()[channel];
        let unit = grana_measure::Unit::length(state.scene.space()).suffix();
        let mut summary = format!(
            "{} · {}",
            state.scene.dataset.name(),
            grana_i18n::annotation::kymograph_span(
                language,
                kymograph.length(),
                unit,
                kymograph.frame_count(),
            )
        );
        if let Some((low, high)) = kymograph.range(channel) {
            summary.push_str(" · ");
            summary.push_str(&grana_i18n::annotation::kymograph_range(
                language, low, high,
            ));
        }
        let heading = grana_chart::Heading::new(
            format!("{} · {}", annotation.name(), info.name()),
            grana_i18n::annotation::kymograph_axis(language),
            grana_i18n::annotation::profile_offset(language, unit),
        )
        .with_summary(summary)
        .with_empty(grana_i18n::annotation::empty_kymograph(language))
        .with_language(language);
        let page = grana_chart::Page::Kymograph(Box::new(grana_chart::KymographChart::new(
            heading,
            kymograph,
            channel,
            info.tint(),
        )));
        let theme = *ctx.theme();
        let style = grana_chart::Style::card(&theme, grana_chart::DistributionStyle::Box)
            .with_language(language);
        let mut digest = annotation
            .name()
            .bytes()
            .fold(0x9e37_79b9_7f4a_7c15u64 ^ channel as u64, |hash, byte| {
                hash.rotate_left(5) ^ u64::from(byte)
            });
        for time in 0..kymograph.frame_count() {
            if let Some(context) = kymograph.context(time) {
                digest = digest.rotate_left(7) ^ u64::from(context.frame()) ^ context.digest();
            }
            if let Some(frame) = kymograph.samples(time) {
                for sample in frame {
                    digest = digest.rotate_left(3) ^ u64::from(sample.offset().to_bits());
                    for value in sample.values() {
                        digest = digest.rotate_left(5) ^ u64::from(value.to_bits());
                    }
                }
            }
        }
        let chart = grana_ui::canvas(Length::Fill, 180.0).view(digest, move |_, painter, info| {
            page.paint(painter, info.rect, &style, &grana_chart::Decor::default());
        });
        children.push(chart);
    }
    if stale {
        children.push(view::weak(
            ctx,
            grana_i18n::annotation::stale_sample(language),
        ));
    }
    let label = if kymograph.is_some() {
        grana_i18n::annotation::resample_kymograph(language)
    } else {
        grana_i18n::annotation::sample_kymograph(language)
    };
    children.push(
        view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
            .named("annotation.kymograph.sample")
            .press(Message::Command(Command::SampleKymograph { id })),
    );
    Some(view::card(ctx, 8.0, children))
}

#[derive(Hash)]
struct PointTable {
    headings: [String; 4],
    rows: Vec<PointRow>,
}

#[derive(Hash)]
struct PointRow {
    name: String,
    values: Option<[u64; 4]>,
}

fn measurement_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let id = state.scene.annotations.selected()?;
    let annotation = state.scene.annotations.get(id)?;
    if annotation.kind().tag() != AnnotationTag::Point {
        return None;
    }
    let language = ctx.language();
    let frame = annotation.sample_frame(state.scene.time());
    let sample = annotation.sample(frame);
    let current = sample.filter(|sample| sample.context() == state.scene.sampling_context(frame));
    let placement = scope(state, language, Some(frame));
    let detail = format!(
        "{placement} · {}",
        grana_i18n::annotation::reach_voxels(language, POINT_REACH_VOXELS)
    );
    let title = view::card_title(
        ctx,
        Icon::Target,
        grana_i18n::annotation::measurement_point(language),
        Some(&detail),
    );
    let mut children = vec![title];
    match current {
        Some(sample) if sample.channels().iter().any(Option::is_some) => {
            children.push(point_table_card(ctx, state, sample));
        }
        Some(_) => children.push(view::weak(
            ctx,
            grana_i18n::annotation::outside_dataset(language),
        )),
        None => children.push(view::weak(
            ctx,
            match sample.is_some() {
                true => grana_i18n::annotation::stale_sample(language),
                false => grana_i18n::annotation::not_sampled(language),
            },
        )),
    }
    let label = match current {
        Some(_) => grana_i18n::annotation::resample(language),
        None => grana_i18n::annotation::sample_point(language),
    };
    children.push(
        view::button_with(ctx, label, Role::SurfaceHigh, Length::Fill)
            .named("annotation.point.sample")
            .press(Message::Command(Command::SamplePoint { id })),
    );
    Some(view::card(ctx, 8.0, children))
}

fn point_table_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    sample: &PointSample,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let language = ctx.language();
    let channels = state.scene.dataset.channels();
    let rows = sample
        .channels()
        .iter()
        .enumerate()
        .map(|(index, statistics)| PointRow {
            name: channels.get(index).map_or_else(
                || (index + 1).to_string(),
                |channel| channel.name().to_string(),
            ),
            values: statistics.map(|statistics| {
                [
                    statistics.mean().to_bits(),
                    statistics.minimum().to_bits(),
                    statistics.maximum().to_bits(),
                    statistics.deviation().to_bits(),
                ]
            }),
        })
        .collect::<Vec<_>>();
    let table = PointTable {
        headings: [
            grana_i18n::annotation::point_mean(language).to_string(),
            grana_i18n::annotation::point_minimum(language).to_string(),
            grana_i18n::annotation::point_maximum(language).to_string(),
            grana_i18n::annotation::point_deviation(language).to_string(),
        ],
        rows,
    };
    let height = POINT_HEADER + table.rows.len() as f32 * POINT_ROW;
    let font = theme.font(Level::Caption);
    grana_ui::canvas(Length::Fill, height).view(table, move |table, painter, info| {
        let rect = info.rect;
        let heading = TextStyle::new(font, theme.palette.on_surface_variant())
            .aligned(Align::End)
            .truncating();
        for (column, text) in table.headings.iter().enumerate() {
            painter.text_in(cell(rect, rect.min.y, column), text, heading, Align::Center);
        }
        for (row, entry) in table.rows.iter().enumerate() {
            let top = rect.min.y + POINT_HEADER + row as f32 * POINT_ROW;
            painter.text_in(
                Rect::from_min_max(
                    Vec2::new(rect.min.x, top),
                    Vec2::new(rect.max.x - 4.0 * POINT_COLUMN, top + POINT_ROW),
                ),
                &entry.name,
                TextStyle::new(font, theme.palette.on_surface()).truncating(),
                Align::Center,
            );
            let Some(values) = entry.values else {
                painter.text_in(
                    cell(rect, top, 0),
                    "\u{2014}",
                    TextStyle::new(font, theme.palette.on_surface_variant()).aligned(Align::End),
                    Align::Center,
                );
                continue;
            };
            for (column, value) in values.into_iter().enumerate() {
                painter.text_in(
                    cell(rect, top, column),
                    &number(f64::from_bits(value)),
                    TextStyle::new(font, theme.palette.on_surface()).aligned(Align::End),
                    Align::Center,
                );
            }
        }
    })
}

fn cell(rect: Rect, top: f32, column: usize) -> Rect {
    let right = rect.max.x - (3 - column) as f32 * POINT_COLUMN;
    Rect::from_min_max(
        Vec2::new(right - POINT_COLUMN, top),
        Vec2::new(right, top + POINT_ROW),
    )
}

fn number(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude >= 1.0e5 {
        format!("{value:.1e}")
    } else if magnitude >= 1.0e3 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

fn point_mean(state: &View<'_>, annotation: &Annotation) -> Option<String> {
    if state.scene.dataset.channels().len() != 1 {
        return None;
    }
    let frame = annotation.sample_frame(state.scene.time());
    let sample = annotation.sample(frame)?;
    if sample.context() != state.scene.sampling_context(frame) {
        return None;
    }
    let statistics = sample.channels().first().copied().flatten()?;
    Some(number(statistics.mean()))
}

fn region_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let region = state.scene.region;
    let language = ctx.language();
    let enabled = region.enabled();
    let size = region.size();
    let detail = if enabled {
        let unit = grana_measure::Unit::length(state.scene.space()).suffix();
        format!(
            "{} × {} × {} {unit}",
            size.x.round(),
            size.y.round(),
            size.z.round()
        )
    } else {
        grana_i18n::annotation::whole_volume(language).to_string()
    };
    let title = view::card_title(
        ctx,
        Icon::Filter,
        grana_i18n::annotation::region_of_interest(language),
        Some(detail.as_str()),
    );
    let current = region;
    let mut children = vec![
        title,
        view::toggle_row(
            ctx,
            "annotation.region",
            grana_i18n::annotation::restrict_region(language),
            enabled,
            move |on| {
                let mut region = current;
                region.set_enabled(on);
                Command::SetRegion(region)
            },
        ),
    ];
    if enabled {
        let half = 0.5 * state.scene.dataset.world_size();
        let whole = grana_volume::Region::full(-half, half);
        let clear = view::button_with(
            ctx,
            grana_i18n::common::clear(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named("annotation.region.clear")
        .press(Message::Command(Command::SetRegion(whole)));
        children.push(clear);
    }
    view::card(ctx, 8.0, children)
}
