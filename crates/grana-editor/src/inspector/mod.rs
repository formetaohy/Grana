use glam::{Vec2, Vec3};

use grana_optics::{Psf, PsfParams};
use grana_scene::{MaskFilter, RelationField};
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Color, Corners, Edges, Element, Icon, IconStyle, Key, Length, Level,
    Motion, Rect, Role, TextStyle, icon,
};
use grana_volume::{Clip, Intensity, Projection, TransferFunction};

use crate::message::Message;
use crate::state::View;
use crate::view;

mod channel;
mod display;
mod render;
mod scene;

use channel::channels;
use display::display;
use render::{clip, rendering, slice};
use scene::{drift, mask, region, registration};

pub(crate) fn panel_width() -> f32 {
    crate::panel::SIDEBAR_WIDTH - crate::panel::SIDEBAR_PAD * 2.0
}

pub(crate) fn card_width() -> f32 {
    panel_width() - 24.0
}

pub(crate) fn source<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let has_series = state.series.entries.len() >= 2;
    let language = state.workspace.language;
    let loading = state.io.loading;
    let document = state.io.document.as_ref();
    let labels = state.io.label.as_ref();
    if !has_series && loading.is_none() && document.is_none() && labels.is_none() {
        return hidden();
    }
    let mut children = Vec::new();
    if has_series {
        children.push(series(ctx, state));
    }
    if let Some(name) = loading {
        children.push(progress_row(ctx, name));
    }
    if let Some((label, done, total)) = document {
        children.push(progress_row(ctx, &headline(label, *done, *total, language)));
    }
    if let Some((label, done, total)) = labels {
        children.push(progress_row(ctx, &headline(label, *done, *total, language)));
    }
    view::card(ctx, 6.0, children)
}

fn headline(
    label: &grana_i18n::task::Label,
    done: usize,
    total: usize,
    language: grana_i18n::Language,
) -> String {
    let text = label.text(language);
    done.checked_mul(100)
        .and_then(|percent| percent.checked_div(total))
        .map_or_else(|| text.clone(), |percent| format!("{text} · {percent}%"))
}

pub(crate) fn channels_body<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    vec![channels(ctx, state), display(ctx, state)]
}

pub(crate) fn view_body<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let mut elements = Vec::new();
    if state.plate.is_some() {
        elements.push(plate(ctx, state));
    }
    let group_gap = ctx.theme().metrics.group_gap();
    let show_views = !state.views.is_empty() || state.access.author();
    let count = if show_views { 5 } else { 4 };
    let mut group = vec![
        camera(ctx, state, 0, count),
        slice(ctx, state, 1, count),
        clip(ctx, state, 2, count),
        rendering(ctx, state, 3, count),
    ];
    if show_views {
        group.push(views(ctx, state, 4, count));
    }
    let optics_group = grana_ui::column().gap(group_gap).children(group);
    elements.push(optics_group);
    elements
}

fn camera<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    index: usize,
    count: usize,
) -> Element<'a, Message> {
    let camera = state.camera();
    let projection = camera.projection();
    let language = ctx.language();
    let key = Key::new("camera.card");
    let open = state.workspace.disclosures.is_open(key);
    let mut children = Vec::new();
    if open {
        let modes = grana_display::CameraProjection::ALL
            .map(|projection| projection_label(language, projection));
        if camera.slice().is_none() {
            let selector = view::segmented_fill(
                ctx,
                "camera.projection",
                &modes,
                projection.index(),
                Message::SetCameraProjection,
            );
            children.push(selector);
        }
        if !projection.orthographic() && camera.slice().is_none() {
            let world = state.scene.dataset.world_size();
            let aperture = camera.aperture();
            let limit = (0.08 * world.length()).max(1.0e-3);
            let readout = if aperture > 0.0 {
                format!(
                    "{aperture:.2} {}",
                    grana_measure::Unit::length(state.scene.space()).suffix()
                )
            } else {
                grana_i18n::inspector::aperture_off(language).to_string()
            };
            children.push(view::slider_event(
                ctx,
                "camera.aperture",
                Some(grana_i18n::inspector::aperture(language)),
                aperture.clamp(0.0, limit),
                0.0..=limit,
                &readout,
                Message::SetAperture,
            ));
            let focus = camera.focus();
            let span = camera.distance();
            let range = (0.1 * span)..=(6.0 * span);
            let readout = format!(
                "{focus:.2} {}",
                grana_measure::Unit::length(state.scene.space()).suffix()
            );
            children.push(view::slider_event(
                ctx,
                "camera.focus",
                Some(grana_i18n::inspector::focus(language)),
                focus.clamp(*range.start(), *range.end()),
                range,
                &readout,
                Message::SetFocus,
            ));
            if aperture > 0.0 {
                children.push(
                    view::button_with(
                        ctx,
                        grana_i18n::inspector::focus_pivot(language),
                        Role::SurfaceHigh,
                        Length::Fill,
                    )
                    .named("camera.focus_pivot")
                    .press(Message::FocusCamera),
                );
            }
        }
    }
    view::disclosure_group_card(
        ctx,
        (index, count),
        key,
        (
            Icon::Camera,
            grana_i18n::inspector::camera(language),
            Some(projection_label(language, projection)),
        ),
        children,
        open,
    )
}

fn projection_label(
    language: grana_i18n::Language,
    projection: grana_display::CameraProjection,
) -> &'static str {
    match projection {
        grana_display::CameraProjection::Perspective => {
            grana_i18n::inspector::perspective(language)
        }
        grana_display::CameraProjection::Orthographic => {
            grana_i18n::inspector::orthographic(language)
        }
    }
}

fn views<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    index: usize,
    count: usize,
) -> Element<'a, Message> {
    let saved = state.views.len();
    let language = ctx.language();
    let detail = grana_i18n::inspector::saved_views(language, saved);
    let key = Key::new("views.card");
    let open = state.workspace.disclosures.is_open(key);
    let mut children = Vec::new();
    if open {
        if state.access.author() {
            children.push(
                view::button_with(
                    ctx,
                    grana_i18n::inspector::save_current_view(language),
                    Role::SurfaceHigh,
                    Length::Fill,
                )
                .named("view.save")
                .press(Message::Command(Command::SaveView)),
            );
        }
        let authoring = state.access.author();
        for (slot, named) in state.views.iter().enumerate() {
            let name = named.name.clone();
            let apply = view::button_with(ctx, &name, Role::Tonal, Length::Fill)
                .named(&format!("view.apply.{slot}"))
                .press(Message::Command(Command::ApplyView(slot)));
            if !authoring {
                children.push(apply);
                continue;
            }
            let remove = view::icon_button(
                ctx,
                &format!("view.remove.{slot}"),
                Icon::Close,
                28.0,
                Role::Standard,
                grana_i18n::inspector::remove_view(language),
                Message::Command(Command::RemoveView(slot)),
            );
            children.push(
                grana_ui::row()
                    .gap(6.0)
                    .align(Align::Center)
                    .children([apply, remove]),
            );
        }
    }
    view::disclosure_group_card(
        ctx,
        (index, count),
        key,
        (
            Icon::Cube,
            grana_i18n::inspector::views(language),
            Some(&detail),
        ),
        children,
        open,
    )
}

fn plate<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let Some(view) = state.plate else {
        return hidden();
    };
    let source = view.plate;
    let language = ctx.language();
    let detail = grana_i18n::inspector::plate_summary(
        language,
        source.rows(),
        source.columns(),
        source.len(),
    );
    let title = view::card_title(ctx, Icon::Grid, source.name(), Some(&detail));
    let current = view.selected_well().map_or_else(
        || grana_i18n::inspector::no_field_of_view(language).to_string(),
        |well| {
            let fields = well.fields().len();
            if fields == 1 {
                grana_i18n::inspector::well_single_field(language, well.label(), fields)
            } else {
                grana_i18n::inspector::well_fields(language, well.label(), fields)
            }
        },
    );
    let caption = view::caption(ctx, &current);
    let browse = view::button_with(
        ctx,
        grana_i18n::inspector::browse_wells(language),
        Role::Tonal,
        Length::Fill,
    )
    .named("plate.browse")
    .press(Message::SetPanel(Some(crate::panel::Panel::Plate)));
    view::card(ctx, 6.0, vec![title, caption, browse])
}

pub(crate) fn objects_body<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let mut elements = crate::object_panel::view(ctx, state);
    if state.access.author() {
        let group_gap = ctx.theme().metrics.group_gap();
        let roi = region(ctx, state, 0, 4);
        let drift_card = drift(ctx, state, 1, 4);
        let registration_card = registration(ctx, state, 2, 4);
        let mask_card = mask(ctx, state, 3, 4);
        elements.push(grana_ui::column().gap(group_gap).children([
            roi,
            drift_card,
            registration_card,
            mask_card,
        ]));
    }
    elements
}

pub(crate) fn hidden<'a>() -> Element<'a, Message> {
    grana_ui::canvas(Length::Fixed(0.0), 0.0)
        .view_static(|_painter, _info| {})
        .at(Rect::ZERO)
}

pub(crate) fn centered<'a>(height: f32, child: Element<'a, Message>) -> Element<'a, Message> {
    grana_ui::column()
        .width(Length::Auto)
        .height(Length::Fixed(height))
        .justify(Align::Center)
        .children([child])
}

fn series<'a>(ctx: &mut BuildContext<'_, Message>, state: &'a View<'a>) -> Element<'a, Message> {
    let language = ctx.language();
    let unit = match state.scene.dataset.origin() {
        grana_scene::Origin::Czi => grana_i18n::inspector::scene(language),
        _ => grana_i18n::inspector::series(language),
    };
    let options = state
        .series
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let label = entry
                .name()
                .map_or_else(|| format!("{unit} {}", index + 1), |name| name.to_string());
            (index, label)
        })
        .collect::<Vec<_>>();
    let selected = state.series.selected;
    form_combo(
        ctx,
        "dataset.series",
        unit,
        &options,
        Some(selected),
        card_width() - crate::panel::FORM_LABEL,
        move |index| Message::Command(Command::SelectSeries(index)),
    )
}

fn progress_row<'a>(ctx: &mut BuildContext<'_, Message>, text: &str) -> Element<'a, Message> {
    let loading = view::loading(ctx);
    let caption = view::caption(ctx, text);
    grana_ui::row()
        .gap(8.0)
        .align(Align::Center)
        .children([loading, caption])
}

pub(crate) fn disclosure<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    title: &str,
    open: bool,
    children: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let font = theme.font(Level::Label);
    let token = Key::new(key);
    let arrow = ctx.animate(
        token.then("arrow").id(),
        if open { 1.0 } else { 0.0 },
        Motion::spatial_fast(),
    );
    let label = title.to_string();
    let header = grana_ui::canvas(Length::Fill, 26.0)
        .view((label.clone(), arrow.to_bits()), move |_, painter, info| {
            let rect = info.rect;
            if info.hover > 0.01 {
                painter.rect(
                    rect.expand(2.0),
                    Corners::all(theme.metrics.corner_sm()),
                    palette.on_surface().with_alpha(0.08 * info.hover),
                );
            }
            painter.text_in(
                Rect::from_min_max(rect.min, Vec2::new(rect.max.x - 22.0, rect.max.y)),
                &label,
                TextStyle::new(
                    font,
                    palette
                        .on_surface_variant()
                        .lerp(palette.on_surface(), info.hover),
                ),
                Align::Center,
            );
            icon::chevron(
                painter,
                Vec2::new(rect.max.x - 9.0, rect.center().y),
                16.0,
                std::f32::consts::FRAC_PI_2 * arrow,
                palette.outline().lerp(palette.on_surface(), info.hover),
                IconStyle::REGULAR,
            );
        })
        .key(token)
        .press(Message::ToggleOpen(token))
        .focus_ring(Corners::all(theme.metrics.corner_sm()))
        .cursor(grana_ui::Cursor::Pointing);
    let mut items = vec![header];
    if open {
        items.push(grana_ui::column().gap(6.0).children(children));
    }
    grana_ui::column().gap(2.0).children(items)
}

pub(crate) fn combo<'a, T: Clone + PartialEq + 'static>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    width: Length,
    popup_width: f32,
    items: &[(T, String)],
    selected: Option<T>,
    select: impl Fn(T) -> Message + 'static,
) -> Element<'a, Message> {
    let labels = items
        .iter()
        .map(|(_, label)| label.clone())
        .collect::<Vec<_>>();
    let index =
        selected.and_then(|selected| items.iter().position(|(value, _)| value == &selected));
    let values = items
        .iter()
        .map(|(value, _)| value.clone())
        .collect::<Vec<_>>();
    let theme = *ctx.theme();
    grana_ui::widget::combo(
        &theme,
        Key::new(key),
        width,
        popup_width,
        &labels,
        index.unwrap_or(0),
        move |index| select(values[index].clone()),
    )
}

pub(crate) fn form_combo<'a, T: Clone + PartialEq + 'static>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    label: &str,
    items: &[(T, String)],
    selected: Option<T>,
    popup_width: f32,
    select: impl Fn(T) -> Message + 'static,
) -> Element<'a, Message> {
    let content = combo(ctx, key, Length::Fill, popup_width, items, selected, select);
    view::form_row(ctx, label, content)
}
