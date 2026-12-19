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
    let heading = grana_ui::row()
        .at(header)
        .gap(8.0)
        .align(Align::Center)
        .children([
            grana_ui::widget::icon(
                task.icon(),
                18.0,
                theme.palette.primary(),
                IconStyle::REGULAR,
            ),
            grana_ui::text(
                task.name(language),
                TextStyle::new(theme.font(Level::Title), theme.palette.on_surface()),
            )
            .width(Length::Fill),
            crate::view::icon_button(
                ctx,
                "sidebar.collapse",
                Icon::Sidebar,
                30.0,
                Role::Standard,
                grana_i18n::header::hide_sidebar(language),
                Message::ToggleSidebar,
            ),
        ]);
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
            content.push(summary(ctx, state));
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
    let surface = theme
        .surface(Role::Sheet, State::Rest)
        .with_corners(Corners::ZERO);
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
    let spacing = match (calibration, note) {
        (Calibration::Uncalibrated, _) => grana_i18n::panel::uncalibrated(language).to_string(),
        (_, Some(note)) => format!(
            "{}×{} µm ({note})",
            grana_measure::significant(voxel.x.into(), 4),
            grana_measure::significant(voxel.z.into(), 4)
        ),
        (_, None) => format!(
            "{}×{} µm",
            grana_measure::significant(voxel.x.into(), 4),
            grana_measure::significant(voxel.z.into(), 4)
        ),
    };
    let mono = theme.font(Level::Monospace);
    let authoring = state.access.author();
    let element = grana_ui::canvas(Length::Fill, 26.0)
        .view(
            (dims.clone(), spacing.clone(), authoring),
            move |_, painter, info| {
                painter.rect(info.rect, Corners::capsule(), palette.surface_container());
                let inner = info.rect.shrink2(Vec2::new(12.0, 0.0));
                let spacing_style = TextStyle::new(mono, palette.primary());
                let spacing_right = if authoring {
                    inner.max.x - 16.0
                } else {
                    inner.max.x
                };
                let spacing_left =
                    (spacing_right - painter.measure(&spacing, spacing_style).x).max(inner.min.x);
                let dims_right = (spacing_left - 8.0).max(inner.min.x);
                painter.text_in(
                    Rect::from_min_max(inner.min, Vec2::new(dims_right, inner.max.y)),
                    &dims,
                    TextStyle::new(mono, palette.on_surface_variant()).truncating(),
                    Align::Center,
                );
                painter.text_in(
                    Rect::from_min_max(
                        Vec2::new(spacing_left, inner.min.y),
                        Vec2::new(spacing_right, inner.max.y),
                    ),
                    &spacing,
                    spacing_style.aligned(Align::End),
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
        .named("sidebar.summary");
    if authoring {
        element
            .press(Message::BeginCalibration)
            .cursor(grana_ui::Cursor::Pointing)
    } else {
        element
    }
}
