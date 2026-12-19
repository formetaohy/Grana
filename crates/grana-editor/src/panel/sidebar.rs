use glam::Vec2;
use grana_ui::{
    Align, BuildContext, Corners, Edges, Element, Icon, IconStyle, Key, Layout as UiLayout, Length,
    Level, Rect, Role, State, TextStyle, icon,
};
use grana_volume::{Calibration, CalibrationOrigin};

use crate::message::Message;
use crate::panel::{Layout, SIDEBAR_PAD};
use crate::state::{ComposeTab, Task, View};

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let rect = layout.sidebar;
    let theme = *ctx.theme();
    let task = state.workspace.task;
    let language = ctx.language();
    let header = Rect::from_min_size(
        Vec2::new(rect.min.x + SIDEBAR_PAD, rect.min.y + 8.0),
        Vec2::new(rect.width() - 2.0 * SIDEBAR_PAD, 36.0),
    );
    let heading = if task == Task::View {
        summary(ctx, state).at(header)
    } else {
        grana_ui::row()
            .at(header)
            .gap(8.0)
            .align(Align::Center)
            .children([
                grana_ui::widget::icon(
                    task.icon(),
                    18.0,
                    theme.palette.on_surface_variant(),
                    IconStyle::REGULAR,
                ),
                grana_ui::text(
                    task.name(language),
                    TextStyle::new(theme.font(Level::Headline), theme.palette.on_surface()),
                )
                .width(Length::Fill),
            ])
    };
    let mut body_top = header.max.y + 6.0;
    let mut elements = vec![heading];
    if task == Task::Compose {
        let tabs = Rect::from_min_size(
            Vec2::new(rect.min.x + SIDEBAR_PAD, body_top),
            Vec2::new(
                rect.width() - 2.0 * SIDEBAR_PAD,
                theme.metrics.control_height(),
            ),
        );
        let labels = ComposeTab::ALL.map(|tab| tab.name(language));
        elements.push(
            crate::view::segmented_fill(
                ctx,
                "compose.tabs",
                &labels,
                state.workspace.compose_tab.index(),
                move |index| Message::SetCompose(ComposeTab::ALL[index]),
            )
            .at(tabs),
        );
        body_top = tabs.max.y + 10.0;
    }
    let mut content = Vec::new();
    match task {
        Task::View => {
            content.push(crate::inspector::source(ctx, state));
            content.extend(crate::inspector::view_body(ctx, state));
        }
        Task::Analyze => {
            content.push(crate::inspector::source(ctx, state));
            content.push(crate::inspector::channels(ctx, state));
            content.extend(crate::inspector::objects_body(ctx, state));
        }
        Task::Edit => content.extend(crate::edit_panel::view(ctx, state)),
        Task::Compose => match state.workspace.compose_tab {
            ComposeTab::Figure => content.extend(crate::figure_panel::sidebar(ctx, state)),
            ComposeTab::Animation => {
                content.extend(crate::animation_panel::sidebar(ctx, state));
            }
        },
        Task::Batch => content.extend(crate::batch_panel::sidebar(ctx, state)),
    }
    let body = Rect::from_min_max(
        Vec2::new(rect.min.x, body_top),
        Vec2::new(rect.max.x, rect.max.y - 8.0),
    );
    let column = grana_ui::column()
        .padding(Edges {
            left: SIDEBAR_PAD,
            top: 4.0,
            right: SIDEBAR_PAD,
            bottom: 16.0,
        })
        .gap(8.0)
        .children(content);
    let scroll = grana_ui::widget::scroll_list(
        Key::new("sidebar.scroll").with(task.index() as u64),
        Length::Fill,
        None,
        0.0,
        [column],
    )
    .at(body);
    elements.push(scroll);
    let surface = theme.surface(Role::Sheet, State::Rest);
    Element::new(UiLayout::column())
        .named("sidebar")
        .at(rect)
        .background(surface)
        .children(elements)
}

fn summary<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let dataset = &state.scene.dataset;
    let extent = dataset.extent();
    let channels = dataset.channels().len();
    let frames = dataset.frame_count();
    let dims = if frames > 1 {
        format!(
            "{}×{}×{} · {}C · {}T",
            extent.x(),
            extent.y(),
            extent.z(),
            channels,
            frames
        )
    } else {
        format!(
            "{}×{}×{} · {}C",
            extent.x(),
            extent.y(),
            extent.z(),
            channels
        )
    };
    let voxel = dataset.voxel_size();
    let calibration = dataset.pyramid().calibration();
    let note = match (state.scene.calibration_origin(), calibration) {
        (CalibrationOrigin::Project, _) => Some(grana_i18n::panel::depth_project(language)),
        (_, Calibration::Recorded | Calibration::Uncalibrated) => None,
        (_, Calibration::Inferred) => Some(grana_i18n::panel::depth_inferred(language)),
        (_, Calibration::Assumed) => Some(grana_i18n::panel::depth_assumed(language)),
        (_, Calibration::Declared) => Some(grana_i18n::panel::depth_declared(language)),
    };
    let spacing = if calibration == Calibration::Uncalibrated {
        grana_i18n::panel::uncalibrated(language).to_string()
    } else {
        let [x, y, z] =
            [voxel.x, voxel.y, voxel.z].map(|n| grana_measure::significant(n.into(), 4));
        let value = format!("{x} × {y} × {z} µm");
        match note {
            Some(note) => format!("{value} ({note})"),
            None => value,
        }
    };
    let mono = theme.font(Level::Monospace);
    let authoring = state.access.author();
    let tooltip = format!("{dims}  ·  {spacing}");
    let element = grana_ui::canvas(Length::Fill, 36.0)
        .view(
            (dims.clone(), spacing.clone(), authoring),
            move |_, painter, info| {
                painter.rect(
                    info.rect,
                    Corners::all(theme.metrics.corner_sm()),
                    palette.on_surface().with_alpha(if authoring {
                        info.hover * 0.06
                    } else {
                        0.0
                    }),
                );
                let inner = info.rect.shrink2(Vec2::new(5.0, 0.0));
                let right = inner.max.x - if authoring { 20.0 } else { 0.0 };
                let mid = inner.center().y;
                painter.text_in(
                    Rect::from_min_max(inner.min, Vec2::new(right, mid)),
                    &dims,
                    TextStyle::new(mono.semibold(), palette.on_surface()).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    Rect::from_min_max(Vec2::new(inner.min.x, mid), Vec2::new(right, inner.max.y)),
                    &spacing,
                    TextStyle::new(mono, palette.on_surface_variant()).truncating(),
                    Align::Center,
                );
                if authoring {
                    icon::paint(
                        Icon::Pencil,
                        painter,
                        Vec2::new(inner.max.x - 6.0, inner.center().y),
                        13.0,
                        palette
                            .on_surface_variant()
                            .lerp(palette.primary(), info.hover),
                        IconStyle::REGULAR,
                    );
                }
            },
        )
        .named("sidebar.summary")
        .tooltip(&tooltip);
    if authoring {
        element
            .press(Message::BeginCalibration)
            .cursor(grana_ui::Cursor::Pointing)
    } else {
        element
    }
}
