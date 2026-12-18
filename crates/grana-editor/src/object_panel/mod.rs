use glam::Vec2;
use grana_analysis::applied::Limit;
use grana_i18n::Language;
use grana_measure::{ChildField, ColocMetric, Dimension, Group, Measurement};
use grana_scene::{
    IntensitySource, Item, Job, ObjectColor, ObjectFrame, ObjectKind, ObjectParams, ObjectSet,
    ObjectSetId, ParamAxis, ParamField, ParamScale, Provenance, RelationField, SEGMENT_FIELDS,
    Scene,
};
use grana_session::Command;
use grana_ui::{
    Align, BuildContext, Color, Corners, Element, Icon, IconStyle, Key, Length, Level, Motion,
    Rect, Role, TextStyle, icon,
};
use grana_volume::{Space, Spacing};

use crate::message::Message;
use crate::state::View;
use crate::view;

mod appearance;
mod card;
mod classifier;
mod detail;
mod filament;
mod localization;
mod metrics;
mod relations;
mod spine;
mod spot;

use appearance::{appearance, appearance_fields};
use card::header_row;
use classifier::classifier;
use detail::{attached, curated, detect, importing, origin, params, seeds, summary};
use metrics::{child_metrics, children_section, coloc_metrics, label_metrics, measure};
use relations::relations;

const HEADER: f32 = 36.0;
const PAD: f32 = 12.0;

fn width() -> f32 {
    crate::inspector::panel_width() - PAD * 2.0
}

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let count = state.scene.objects.len();
    let language = ctx.language();
    let loading = state.io.loading.is_some();
    let authoring = state.access.author();
    let mut elements = if authoring {
        add_menu(ctx, state)
    } else {
        Vec::new()
    };
    elements.insert(0, header(ctx, count, loading, authoring));
    if !state.import.is_empty() {
        elements.insert(1, notes(ctx, state.import));
    }
    if count == 0 {
        elements.push(view::empty_state(
            ctx,
            Icon::Layers,
            grana_i18n::object::no_sets(language),
        ));
        return elements;
    }
    let ids = state
        .scene
        .objects
        .iter()
        .map(ObjectSet::id)
        .collect::<Vec<_>>();
    let sets = ids.len();
    let mut cards = Vec::with_capacity(sets);
    for (position, id) in ids.into_iter().enumerate() {
        cards.push(object(ctx, state, id, position, sets));
    }
    let group_gap = ctx.theme().metrics.group_gap();
    elements.push(grana_ui::column().gap(group_gap).children(cards));
    elements
}

fn notes<'a>(
    ctx: &mut BuildContext<'_, Message>,
    notes: &[grana_session::ImportNote],
) -> Element<'a, Message> {
    let shown = notes.len().min(4);
    let language = ctx.language();
    let detail = grana_i18n::object::unread(language, notes.len());
    let mut children = vec![view::card_title(
        ctx,
        Icon::Warning,
        grana_i18n::object::import_title(language),
        Some(&detail),
    )];
    for note in &notes[..shown] {
        children.push(view::labelled(ctx, note.name(), note.detail()));
    }
    if notes.len() > shown {
        children.push(view::labelled(
            ctx,
            "…",
            &grana_i18n::object::more_notes(language, notes.len() - shown),
        ));
    }
    view::card(ctx, 6.0, children)
}

fn header<'a>(
    ctx: &mut BuildContext<'_, Message>,
    count: usize,
    loading: bool,
    authoring: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let total = crate::inspector::panel_width();
    let spots_label = grana_i18n::object::spots(language);
    let inset = (theme.metrics.control_height() * 0.44).round() + 1.0;
    let lead_w =
        ctx.measure(
            spots_label,
            TextStyle::new(theme.button_font(), Color::WHITE),
        )
        .x + inset * 2.0
            + 20.0;
    let split_w = if authoring {
        lead_w + theme.metrics.group_gap() + theme.metrics.control_height()
    } else {
        0.0
    };
    let title_w = (total - split_w - 8.0).max(60.0);
    let label_style = TextStyle::new(theme.font(Level::Overline), palette.on_surface_variant());
    let badge_style = TextStyle::new(theme.font(Level::Caption), palette.on_surface_variant())
        .aligned(Align::Center);
    let count_text = count.to_string();
    let title = grana_ui::canvas(Length::Fixed(title_w), 30.0).view(
        (count, count_text.clone()),
        move |_, painter, info| {
            let rect = info.rect;
            painter.text_in(
                Rect::from_min_max(
                    Vec2::new(rect.min.x + 4.0, rect.min.y),
                    Vec2::new(rect.max.x - 32.0, rect.max.y),
                ),
                grana_i18n::object::object_sets(language),
                label_style,
                Align::Center,
            );
            if count > 0 {
                let pill = Rect::from_min_size(
                    Vec2::new(rect.max.x - 28.0, rect.center().y - 9.5),
                    Vec2::new(24.0, 19.0),
                );
                painter.rect(pill, Corners::capsule(), palette.surface_container_high());
                painter.text_in(pill, &count_text, badge_style, Align::Center);
            }
        },
    );
    let lead_msg = if loading {
        Message::Noop
    } else {
        Message::Command(Command::AddObject(ObjectKind::Spots))
    };
    let split = view::split_button(
        ctx,
        Some(Icon::Plus),
        spots_label,
        Role::Filled,
        ("objects.add.spots", lead_msg),
        (Key::new("objects.add"), Message::Noop),
    );
    let mut children = vec![title];
    if authoring {
        children.push(split);
    }
    grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fixed(30.0))
        .gap(8.0)
        .align(Align::Center)
        .children(children)
}

fn add_menu<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let loading = state.io.loading.is_some();
    let language = ctx.language();
    let mut rows = Vec::new();
    for (key, symbol, kind) in [
        ("add.spots", Icon::Target, ObjectKind::Spots),
        ("add.surfaces", Icon::Cube, ObjectKind::Surfaces),
        ("add.filaments", Icon::Channel, ObjectKind::Filaments),
        ("add.cells", Icon::Cube, ObjectKind::Cells),
    ] {
        let message = if loading {
            Message::Noop
        } else {
            Message::Command(Command::AddObject(kind))
        };
        rows.push(action_row(
            ctx,
            key,
            symbol,
            kind_name(language, kind),
            message,
        ));
    }
    let message = if loading {
        Message::Noop
    } else {
        Message::Command(Command::AddSegment)
    };
    rows.push(action_row(
        ctx,
        "add.segments",
        Icon::Sparkles,
        grana_i18n::object::segments(language),
        message,
    ));
    if !state.labels.is_empty() {
        rows.push(grana_ui::spacer(8.0));
        rows.push(view::caption(
            ctx,
            grana_i18n::object::import_labels(language),
        ));
        for (index, label) in state.labels.iter().enumerate() {
            let message = if loading {
                Message::Noop
            } else {
                Message::Command(Command::ImportLabels {
                    label: label.clone(),
                })
            };
            rows.push(action_row(
                ctx,
                &format!("add.labels.{index}"),
                Icon::Layers,
                label,
                message,
            ));
        }
    }
    rows.push(grana_ui::spacer(8.0));
    rows.push(view::caption(
        ctx,
        grana_i18n::object::import_tracks(language),
    ));
    let message = if loading {
        Message::Noop
    } else {
        Message::Command(Command::ImportTracks)
    };
    rows.push(action_row(
        ctx,
        "add.tracks",
        Icon::Target,
        grana_i18n::object::import_geff(language),
        message,
    ));
    let message = if loading {
        Message::Noop
    } else {
        Message::Command(Command::ImportLocalizations)
    };
    rows.push(action_row(
        ctx,
        "add.localizations",
        Icon::Layers,
        grana_i18n::object::import_localizations(language),
        message,
    ));
    vec![view::menu(ctx, Key::new("objects.add"), 192.0, rows)]
}

fn action_row<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    symbol: Icon,
    label: &str,
    message: Message,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    grana_ui::popover::action_row(&theme, symbol, label, None)
        .named(key)
        .press(message)
}

fn kind_icon(kind: ObjectKind) -> Icon {
    match kind {
        ObjectKind::Spots => Icon::Target,
        ObjectKind::Surfaces => Icon::Cube,
        ObjectKind::Filaments => Icon::Channel,
        ObjectKind::Cells => Icon::Cube,
        ObjectKind::Spines => Icon::Sparkles,
    }
}

fn kind_name(language: Language, kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Spots => grana_i18n::object::spots(language),
        ObjectKind::Surfaces => grana_i18n::object::surfaces(language),
        ObjectKind::Filaments => grana_i18n::object::filaments(language),
        ObjectKind::Cells => grana_i18n::object::cells(language),
        ObjectKind::Spines => grana_i18n::object::spines(language),
    }
}

fn count_noun(language: Language, kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Spots => grana_i18n::object::spots_noun(language),
        ObjectKind::Surfaces => grana_i18n::object::objects_noun(language),
        ObjectKind::Filaments => grana_i18n::object::filaments_noun(language),
        ObjectKind::Cells => grana_i18n::object::cells_noun(language),
        ObjectKind::Spines => grana_i18n::object::spines_noun(language),
    }
}

fn object<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    id: ObjectSetId,
    position: usize,
    sets: usize,
) -> Element<'a, Message> {
    let Some(set) = state.scene.objects.get(id) else {
        return crate::inspector::hidden();
    };
    let width = width();
    let language = ctx.language();
    let kind = set.kind();
    let merged = set.provenance().is_merged();
    let imported = set.provenance().is_external();
    let imported_root = state
        .scene
        .detection_root(id)
        .and_then(|root| state.scene.objects.get(root))
        .is_some_and(|root| root.provenance().is_external());
    let frames = state.scene.frame_count();
    let time = state.scene.time();
    let detected = set.detected();
    let current = set.frame_handle(time).map(|frame| frame.objects());
    let mean = set
        .spot_frame(time)
        .ok()
        .flatten()
        .and_then(|spots| spots.mean_quality());
    let expanded = state.workspace.expanded(id);
    let mut children = Vec::new();
    children.push(header_row(ctx, state, id, position, sets));
    if expanded {
        children.extend(appearance_fields(ctx, state, id, width));
        if let Some(element) = origin(ctx, state, id) {
            children.push(element);
        }
        if let Some(element) = attached(ctx, state, id) {
            children.push(element);
        }
        if let Some(element) = curated(ctx, state, id) {
            children.push(element);
        }
        if set.provenance().is_traced() && current.is_none() {
            if !set.visible() {
                children.push(
                    view::button_with(
                        ctx,
                        grana_i18n::object::generate_surfaces(language),
                        Role::Filled,
                        Length::Fill,
                    )
                    .press(Message::Command(Command::SetObjectVisible {
                        set: id,
                        visible: true,
                    })),
                );
            } else if set.frame_absent(time) {
                children.push(view::weak(
                    ctx,
                    grana_i18n::object::surface_absent(language),
                ));
            }
        }
        if imported {
            children.extend(importing(ctx, state, id, kind));
        } else if !merged && !imported_root && state.access.author() {
            children.extend(params(ctx, state, id));
            if matches!(
                kind,
                ObjectKind::Surfaces | ObjectKind::Filaments | ObjectKind::Cells
            ) {
                children.extend(seeds(ctx, state, id));
            }
            children.push(detect(ctx, state, id, kind, frames));
            children.extend(filament::controls(ctx, state, id));
            if state.access.author() {
                children.extend(spine::controls(ctx, state, id, width));
                children.extend(spot::controls(ctx, state, id));
            }
        }
        if let Some(element) = summary(ctx, kind, current, mean, detected, frames, time) {
            children.push(element);
        }
        if set.localization().is_some() {
            children.push(localization::card(ctx, state, set));
        }
        if let Some(export) = set.label_export() {
            children.push(view::weak(
                ctx,
                &grana_i18n::object::labels_written(
                    language,
                    export.path(),
                    export.labels(),
                    export.frames(),
                ),
            ));
        }
        if state.access.author() {
            children.extend(classifier(ctx, state, id, width));
        }
        children.extend(appearance(ctx, state, id, width));
        children.extend(card::plugin_transforms(ctx, state, id));
        if state.access.author() {
            children.extend(relations(ctx, state, id));
        }
        children.extend(children_section(ctx, state, id));
        if state
            .scene
            .objects
            .get(id)
            .is_some_and(|set| set.kind().trackable())
        {
            children.push(crate::track_panel::entry(ctx, state, id));
        }
        children.extend(measure(ctx, state, id, time));
        children.extend(filament::branches(ctx, state, id, time));
        if detected > 0 && state.access.author() {
            children.push(
                view::button_with(
                    ctx,
                    grana_i18n::object::clear_objects(language),
                    Role::Error,
                    Length::Fill,
                )
                .press(Message::Command(Command::ClearObject(id))),
            );
        }
    }
    view::group_card(ctx, position, sets, expanded, 8.0, children)
        .key(Key::new("object").with(id.raw()).then("card"))
}
