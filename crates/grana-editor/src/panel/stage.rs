use glam::Vec2;
use grana_figure::{self as overlay, Handle, Label, Viewport};
use grana_ui::{
    Align, BuildContext, Color, Corners, Edges, Element, Icon, IconStyle, Key, Layer, Length,
    Level, Rect, Role, State, TextStyle, icon,
};

use crate::message::Message;
use crate::panel::{Layout, STAGE_INSET};
use crate::state::View;

const REGION: Color = Color::rgba(0.98, 0.75, 0.29, 0.45);
const REGION_ACTIVE: Color = Color::rgba(0.98, 0.85, 0.48, 0.98);
const RECORD: Color = Color::rgba(1.0, 0.54, 0.48, 1.0);

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
    full: Rect,
) -> Vec<Element<'a, Message>> {
    let mut elements = Vec::new();
    let theme = *ctx.theme();
    let palette = theme.palette;
    let backdrop = palette.surface_dim();
    let gallery = state.panes.gallery();
    let frames = state
        .panes
        .iter_active()
        .map(|(index, pane)| {
            let region = pane.stage().region();
            let quad = pane.stage().quad();
            (index, region, quad)
        })
        .collect::<Vec<_>>();
    let key = frames
        .iter()
        .map(|(index, region, quad)| (*index, *region, edges(*quad)))
        .collect::<Vec<_>>();
    let content = grana_ui::canvas(Length::Fill, full.height())
        .view(key, move |_, painter, info| {
            painter.rect(info.rect, Corners::ZERO, backdrop);
            for (index, _, quad) in &frames {
                painter.scene_pane(
                    *index,
                    *quad,
                    Corners::all(if gallery { 14.0 } else { 22.0 }),
                    [0.0, 0.0, 1.0, 1.0],
                );
            }
        })
        .named("stage.content")
        .at(full)
        .layer(Layer::Content);
    elements.push(content);
    for (index, pane) in state.panes.iter_active() {
        if gallery {
            elements.push(crosshair_view(state, index, pane.stage().viewport()));
        }
        elements.push(overlay_view(state, index, pane.stage().viewport()));
        if pane.camera().slice().is_none() {
            elements.extend(region_handles(state, index, pane.stage().viewport()));
        }
        if gallery {
            elements.push(pane_chip(ctx, state, index, pane.stage().viewport()));
        }
    }
    elements.extend(recording_chip(ctx, layout, state));
    elements.extend(viewer_chip(ctx, layout, state));
    elements.extend(mask_bar(ctx, state, layout));
    elements
}

fn crosshair_view<'a>(state: &'a View<'a>, pane: usize, rect: Rect) -> Element<'a, Message> {
    let camera = state.panes.pane(pane).camera();
    let key = (
        pane,
        edges(rect),
        camera.digest(),
        crate::fitting::ortho_slices(state.scene, state.panes),
    );
    grana_ui::canvas(Length::Fill, rect.height())
        .view(key, move |_, painter, _info| {
            let previous = painter.clip();
            painter.push_clip(rect, Corners::ZERO);
            if camera.slice().is_some() {
                for line in crate::fitting::crosshair_lines(state.scene, state.panes, pane) {
                    painter.segment(
                        line.from,
                        line.to,
                        1.4,
                        grana_figure::AXIS_COLORS[line.axis],
                    );
                }
            } else {
                for (axis, segments) in
                    crate::fitting::section_frames(state.scene, state.panes, pane)
                {
                    for (from, to) in segments {
                        painter.segment(from, to, 1.2, grana_figure::AXIS_COLORS[axis]);
                    }
                }
            }
            painter.pop_clip(previous);
        })
        .key(Key::index("stage.crosshair", pane))
        .at(rect)
        .layer(Layer::Content)
}

fn pane_chip<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    index: usize,
    viewport: Rect,
) -> Element<'a, Message> {
    const NAMES: [&str; 4] = ["3D", "XY", "XZ", "YZ"];
    let focused = state.panes.focus() == index;
    let theme = *ctx.theme();
    let palette = theme.palette;
    let tint = if focused {
        palette.primary()
    } else {
        palette.on_surface_variant()
    };
    let fill = if focused {
        palette.primary_container()
    } else {
        palette.surface_container_high()
    };
    let font = theme.font(Level::Label);
    let name = state
        .panes
        .pane(index)
        .camera()
        .slice()
        .map_or(NAMES[0], |slice| NAMES[3 - slice.axis()]);
    let origin = viewport.min + Vec2::new(STAGE_INSET, STAGE_INSET);
    grana_ui::canvas(Length::Fixed(34.0), 20.0)
        .view((index, focused, name), move |_, painter, info| {
            let rect = info.rect;
            painter.rect(rect, Corners::capsule(), fill);
            painter.text_in(
                rect,
                name,
                TextStyle::new(font, tint).aligned(Align::Center),
                Align::Center,
            );
        })
        .key(Key::index("stage.pane", index))
        .at(Rect::from_min_size(origin, Vec2::new(34.0, 20.0)))
        .layer(Layer::Content)
}

fn viewer_chip<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    if state.access.author() || state.io.exporting.is_some() {
        return Vec::new();
    }
    let origin = layout.safe.shrink(STAGE_INSET).min
        + Vec2::new(if state.panes.gallery() { 42.0 } else { 0.0 }, 0.0);
    let tint = ctx.theme().palette.tertiary();
    let language = ctx.language();
    vec![
        chip(
            ctx,
            "figure.readonly",
            layout.safe,
            origin,
            Icon::Lock,
            grana_i18n::app::read_only(language),
            tint,
        )
        .tooltip(grana_i18n::app::read_only_detail(language)),
    ]
}

fn mask_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(brush) = state.workspace.tool.mask() else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(brush.set) else {
        return Vec::new();
    };
    let language = ctx.language();
    let names = crate::state::MaskBrushTool::ALL
        .map(|tool| crate::state::MaskBrushTool::name(tool, language));
    let tools = crate::view::segmented_fill(
        ctx,
        "mask.tool",
        &names,
        brush.tool.index(),
        Message::SetMaskTool,
    );
    let title = crate::view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::annotation::paint_mask(language),
        Some(set.name()),
    );
    let mut rows = vec![title, tools];
    if brush.tool.wand() {
        rows.push(crate::view::slider_event(
            ctx,
            "mask.tolerance",
            Some(grana_i18n::annotation::tolerance(language)),
            brush.tolerance,
            0.0..=0.5,
            &format!("{:.02}", brush.tolerance),
            Message::SetMaskTolerance,
        ));
    } else {
        rows.push(crate::view::slider_event(
            ctx,
            "mask.radius",
            Some(grana_i18n::annotation::radius(language)),
            brush.radius,
            0.1..=20.0,
            &grana_figure::value(
                brush.radius,
                grana_measure::Unit::length(state.scene.space()),
                2,
            ),
            Message::SetMaskRadius,
        ));
    }
    let inner = ctx.theme().metrics.corner_xs();
    let gap = ctx.theme().metrics.group_gap();
    rows.push(
        grana_ui::row().gap(gap).children([
            crate::view::button_shaped(
                ctx,
                grana_i18n::common::clear(language),
                Role::SurfaceHigh,
                Length::Fill,
                Corners::split_leading(inner),
            )
            .named("mask.clear")
            .press(Message::Command(grana_session::Command::ClearMask(
                brush.set,
            ))),
            crate::view::button_shaped(
                ctx,
                grana_i18n::common::done(language),
                Role::Filled,
                Length::Fill,
                Corners::split_trailing(inner),
            )
            .named("mask.done")
            .press(Message::DisarmMask),
        ]),
    );
    let width = 264.0;
    let height = 152.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width, height),
    );
    let surface = ctx
        .theme()
        .surface(Role::Menu, State::Rest)
        .with_corners(Corners::all(ctx.theme().metrics.corner_xl()));
    vec![
        grana_ui::column()
            .padding(Edges::all(12.0))
            .gap(8.0)
            .background(surface)
            .children(rows)
            .at(rect)
            .layer(Layer::Popup),
    ]
}

fn viewport<'a>(
    state: &'a View<'a>,
    camera: &'a grana_display::Camera,
    rect: Rect,
    safe: Rect,
    labels: &'a [Label],
    annotations: &'a [grana_figure::AnnotationItem],
) -> Viewport<'a> {
    let preview = state.workspace.preview.and_then(|(set, observation)| {
        crate::fitting::observation_position(state.scene, set, observation, state.scene.time())
    });
    Viewport {
        camera,
        world: state.scene.dataset.world_size(),
        rect,
        safe,
        region: &state.scene.region,
        clip: state.scene.clip,
        legends: state.workspace.overlay.legends(),
        labels,
        labels_scratch: state.workspace.overlay.scratch(),
        annotations,
        pending: state.workspace.tool.pending(),
        preview,
        fault: state.workspace.overlay.fault(),
        space: state.scene.space(),
    }
}

#[derive(Clone, Copy, Hash)]
struct OverlayKey {
    revision: grana_scene::Revision,
    labels: u64,
    camera: u64,
    viewport: [u32; 4],
    safe: [u32; 4],
    world: [u32; 3],
    pending: [u32; 4],
    preview: u64,
    language: grana_i18n::Language,
    pane: usize,
}

impl OverlayKey {
    fn new(
        state: &View<'_>,
        pane: usize,
        camera: &grana_display::Camera,
        rect: Rect,
        safe: Rect,
    ) -> Self {
        Self {
            revision: state.revision,
            labels: state.workspace.overlay.stamp(),
            camera: camera.digest(),
            viewport: edges(rect),
            safe: edges(safe),
            world: state
                .scene
                .dataset
                .world_size()
                .to_array()
                .map(f32::to_bits),
            pending: state.workspace.tool.pending().map_or([0; 4], |at| {
                [at[0].to_bits(), at[1].to_bits(), at[2].to_bits(), 1]
            }),
            preview: preview_stamp(state),
            language: state.workspace.language,
            pane,
        }
    }
}

fn preview_stamp(state: &View<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if let Some((set, observation)) = state.workspace.preview {
        set.raw().hash(&mut hasher);
        observation.time().hash(&mut hasher);
        observation.object().hash(&mut hasher);
        observation.track().hash(&mut hasher);
    }
    hasher.finish()
}

fn edges(rect: Rect) -> [u32; 4] {
    [
        rect.min.x.to_bits(),
        rect.min.y.to_bits(),
        rect.max.x.to_bits(),
        rect.max.y.to_bits(),
    ]
}

fn overlay_view<'a>(state: &'a View<'a>, pane: usize, rect: Rect) -> Element<'a, Message> {
    let camera = state.panes.pane(pane).camera();
    let safe = rect.shrink(STAGE_INSET);
    let key = OverlayKey::new(state, pane, camera, rect, safe);
    grana_ui::canvas(Length::Fill, rect.height())
        .view(key, move |_, painter, _info| {
            let sliced = camera.slice().is_some();
            let labels = if sliced {
                &[][..]
            } else {
                state.workspace.overlay.labels()
            };
            let annotations = overlay::annotations(state.scene, state.scene.time());
            let viewport = viewport(state, camera, rect, safe, labels, &annotations);
            overlay::paint(painter, &viewport);
        })
        .key(Key::index("stage.overlay", pane))
        .at(rect)
        .layer(Layer::Content)
}

fn region_handles<'a>(state: &'a View<'a>, pane: usize, rect: Rect) -> Vec<Element<'a, Message>> {
    let labels: [Label; 0] = [];
    let annotations: [grana_figure::AnnotationItem; 0] = [];
    let camera = state.panes.pane(pane).camera();
    let viewport = viewport(
        state,
        camera,
        rect,
        rect.shrink(STAGE_INSET),
        &labels,
        &annotations,
    );
    overlay::handles(&viewport)
        .into_iter()
        .map(move |handle| region_handle(pane, handle))
        .collect()
}

fn region_handle<'a>(pane: usize, handle: Handle) -> Element<'a, Message> {
    let Handle {
        axis,
        side,
        rect,
        screen,
        world_per_point,
    } = handle;
    let direction = screen / screen.length();
    grana_ui::canvas(Length::Fixed(rect.width()), rect.height())
        .view_static(move |painter, info| {
            let active = info.hover.max(info.press);
            painter.rect(
                info.rect,
                Corners::capsule(),
                REGION.lerp(REGION_ACTIVE, active),
            );
        })
        .key(Key::new(format!("region.handle.{pane}.{axis}.{side}")))
        .at(rect)
        .layer(Layer::Content)
        .on_drag_vector(move |delta| {
            Some(Message::Region {
                axis,
                side,
                delta: delta.dot(direction) * world_per_point,
            })
        })
}

fn recording_chip<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let Some((frame, frames)) = state.io.exporting else {
        return Vec::new();
    };
    let origin = layout.safe.shrink(STAGE_INSET).min
        + Vec2::new(if state.panes.gallery() { 42.0 } else { 0.0 }, 0.0);
    let title = grana_i18n::annotation::recording(ctx.language(), frame, frames);
    vec![chip(
        ctx,
        "figure.recording",
        layout.safe,
        origin,
        Icon::Record,
        &title,
        RECORD,
    )]
}

fn chip<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    pane: Rect,
    origin: Vec2,
    symbol: Icon,
    title: &str,
    tint: Color,
) -> Element<'a, Message> {
    let style = TextStyle::new(ctx.theme().font(Level::Label), tint);
    let maximum = (pane.width() - 64.0).max(96.0);
    let layout = ctx.layout_text(title, style, maximum);
    let width = (layout.size.x + 40.0).min(maximum + 24.0);
    let surface = ctx.theme().surface(Role::FloatingToolbar, State::Rest);
    grana_ui::canvas(Length::Fixed(width), 28.0)
        .view(
            (symbol, tint, title.to_string()),
            move |_, painter, info| {
                let rect = info.rect;
                icon::paint(
                    symbol,
                    painter,
                    Vec2::new(rect.min.x + 14.0, rect.center().y),
                    14.0,
                    tint,
                    IconStyle::FILLED,
                );
                painter.text(
                    &layout,
                    Vec2::new(rect.min.x + 25.0, rect.min.y + 6.0),
                    tint,
                );
            },
        )
        .named(key)
        .at(Rect::from_min_size(origin, Vec2::new(width, 28.0)))
        .background(surface)
}

pub(super) fn toast<'a>(
    ctx: &mut BuildContext<'_, Message>,
    layout: &Layout,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let (text, kind) = match (state.io.failure, state.io.message) {
        (Some(failure), _) => (failure.to_string(), grana_session::Kind::Error),
        (None, Some(message)) => (message.text(ctx.language()), message.kind()),
        (None, None) => return Vec::new(),
    };
    let palette = ctx.theme().palette;
    let stage = layout.safe.shrink(STAGE_INSET);
    let ceiling = stage.max.y;
    let width = (stage.width() - 32.0).min(420.0);
    let style = TextStyle::new(ctx.theme().font(Level::Body), palette.on_surface()).wrapping();
    let layout_text = ctx.layout_text(&text, style, width - 56.0);
    let height = (layout_text.size.y + 20.0).max(38.0);
    let rect = Rect::from_min_size(
        Vec2::new(stage.center().x - width * 0.5, ceiling - height),
        Vec2::new(width, height),
    );
    let (mark, tint) = match kind {
        grana_session::Kind::Error => (Icon::Warning, palette.error()),
        grana_session::Kind::Info => (Icon::Info, palette.tertiary()),
    };
    let appear = ctx.animate(
        Key::new(&text).id(),
        1.0,
        grana_ui::Motion::effect_default(),
    );
    let surface = ctx.theme().surface(Role::FloatingToolbar, State::Rest);
    let key = text.clone();
    vec![
        grana_ui::canvas(Length::Fill, height)
            .view(
                (mark, tint, appear.to_bits(), key),
                move |_, painter, info| {
                    let rect = info.rect;
                    icon::paint(
                        mark,
                        painter,
                        Vec2::new(rect.min.x + 18.0, rect.center().y),
                        16.0,
                        tint.with_alpha(tint.alpha * appear),
                        IconStyle::REGULAR,
                    );
                    painter.text(
                        &layout_text,
                        Vec2::new(rect.min.x + 34.0, rect.min.y + 10.0),
                        palette
                            .on_surface()
                            .with_alpha(palette.on_surface().alpha * appear),
                    );
                },
            )
            .named("stage.toast")
            .at(rect)
            .background(surface)
            .layer(Layer::Hud)
            .press(Message::Command(grana_session::Command::DismissNotice))
            .blocks_pointer(),
    ]
}
