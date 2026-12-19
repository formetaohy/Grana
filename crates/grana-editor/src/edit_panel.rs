use grana_scene::{ObjectKind, PixelOutput};
use grana_session::Command;
use grana_ui::{BuildContext, Element, Icon, Length, Role};

use crate::message::Message;
use crate::state::View;
use crate::view;

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let mut children = Vec::new();
    if let Some(card) = active_tool(ctx, state) {
        children.push(card);
    }
    children.push(crate::annotation_panel::tools(ctx, state));
    children.extend(crate::annotation_panel::details(ctx, state));
    children.push(object_tools(ctx, state));
    children.push(crate::annotation_panel::list(ctx, state));
    children
}

fn active_tool<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    if let Some(tool) = state.workspace.annotation_tool {
        return annotation_draft(ctx, state, tool);
    }
    if state.workspace.mask.is_some() {
        return mask_card(ctx, state);
    }
    if state.workspace.pixel.is_some() {
        return pixel_card(ctx, state);
    }
    if state.workspace.filament.is_some() {
        return filament_card(ctx, state);
    }
    if state.workspace.spine.is_some() {
        return spine_card(ctx, state);
    }
    if state.workspace.spot.is_some() {
        return spot_card(ctx, state);
    }
    None
}

fn annotation_draft<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    tool: crate::state::AnnotationTool,
) -> Option<Element<'a, Message>> {
    if !tool.path() {
        return None;
    }
    let language = ctx.language();
    let draft = &state.workspace.annotation_draft;
    let count = draft.len();
    let space = state.scene.space();
    let kind = match tool {
        crate::state::AnnotationTool::Contour => {
            grana_scene::AnnotationKind::try_contour(draft.clone())
        }
        _ => grana_scene::AnnotationKind::try_polyline(draft.clone()),
    };
    let detail = match (&kind, tool) {
        (Some(kind), crate::state::AnnotationTool::Contour) => {
            grana_i18n::annotation::draft_contour(
                language,
                count,
                &grana_figure::value(
                    kind.length().unwrap_or(0.0),
                    grana_measure::Unit::length(space),
                    2,
                ),
                &grana_figure::value(
                    kind.area().unwrap_or(0.0),
                    grana_measure::Unit::area(space),
                    2,
                ),
            )
        }
        (Some(kind), _) => grana_i18n::annotation::draft_path(
            language,
            count,
            &grana_figure::value(
                kind.length().unwrap_or(0.0),
                grana_measure::Unit::length(space),
                2,
            ),
        ),
        (None, _) => grana_i18n::annotation::draft_vertices(language, count),
    };
    let title = view::card_title(ctx, Icon::Ruler, tool.name(language), Some(&detail));
    let cancel = view::button_with(
        ctx,
        grana_i18n::common::cancel(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("annotation.draft.cancel")
    .press(Message::CancelAnnotationDraft);
    let done = view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("annotation.draft.done")
    .enabled(kind.is_some())
    .press(Message::FinishAnnotationDraft);
    Some(view::card(
        ctx,
        8.0,
        vec![title, ctx.button_group([cancel, done])],
    ))
}

fn mask_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let brush = state.workspace.mask?;
    let set = state.scene.objects.get(brush.set)?;
    let language = ctx.language();
    let names = crate::state::MaskBrushTool::ALL
        .map(|tool| crate::state::MaskBrushTool::name(tool, language));
    let tools = view::segmented_fill(
        ctx,
        "mask.tool",
        &names,
        brush.tool.index(),
        Message::SetMaskTool,
    );
    let title = view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::annotation::paint_mask(language),
        Some(set.name()),
    );
    let mut rows = vec![title, tools];
    if brush.tool.wand() {
        rows.push(view::slider_event(
            ctx,
            "mask.tolerance",
            Some(grana_i18n::annotation::tolerance(language)),
            brush.tolerance,
            0.0..=0.5,
            &format!("{:.02}", brush.tolerance),
            Message::SetMaskTolerance,
        ));
    } else {
        rows.push(view::slider_event(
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
    let clear = view::button_with(
        ctx,
        grana_i18n::common::clear(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("mask.clear")
    .press(Message::Command(Command::ClearMask(brush.set)));
    let done = view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("mask.done")
    .press(Message::DisarmMask);
    rows.push(ctx.button_group([clear, done]));
    Some(view::card(ctx, 8.0, rows))
}

fn pixel_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let brush = state.workspace.pixel?;
    let classifier = state
        .scene
        .derived()
        .get(
            brush
                .channel
                .checked_sub(state.scene.base_channels())
                .unwrap_or(usize::MAX),
        )
        .and_then(|entry| entry.spec().operation().pixel_classifier())?;
    let language = ctx.language();
    let name = state
        .scene
        .dataset
        .channels()
        .get(brush.channel)
        .map_or("", |info| info.name());
    let mut class_names = classifier.classes().to_vec();
    class_names.push(grana_i18n::pixel::erase(language).to_string());
    let names = class_names.iter().map(String::as_str).collect::<Vec<_>>();
    let tools = view::segmented_fill(
        ctx,
        "pixel.class",
        &names,
        brush.class.index(classifier.classes().len()),
        Message::SetPixelClass,
    );
    let title = view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::pixel::annotations(language),
        Some(name),
    );
    let radius = view::slider_event(
        ctx,
        "pixel.radius",
        Some(grana_i18n::annotation::radius(language)),
        brush.radius,
        0.1..=20.0,
        &grana_figure::value(
            brush.radius,
            grana_measure::Unit::length(state.scene.space()),
            2,
        ),
        Message::SetPixelRadius,
    );
    let detail = match classifier.model() {
        Some(model) => grana_i18n::pixel::fit(
            language,
            classifier.feature_count(),
            model.weights().len(),
            model.samples(),
            model.accuracy() * 100.0,
        ),
        None => grana_i18n::pixel::untrained(language).to_string(),
    };
    let corrections = classifier
        .strokes()
        .iter()
        .filter(|stroke| stroke.is_correction())
        .count();
    let mut detail = format!(
        "{} · {}",
        detail,
        grana_i18n::pixel::strokes(language, classifier.strokes().len())
    );
    if corrections > 0 {
        detail.push_str(&format!(
            " · {}",
            grana_i18n::pixel::corrections(language, corrections)
        ));
    }
    let (output_label, output_role, next_output) = match classifier.output() {
        PixelOutput::Target => (
            grana_i18n::pixel::show_uncertainty(language),
            Role::SurfaceHigh,
            PixelOutput::Uncertainty,
        ),
        PixelOutput::Uncertainty => (
            grana_i18n::pixel::show_target(language),
            Role::Tonal,
            PixelOutput::Target,
        ),
    };
    let output = view::button_with(ctx, output_label, output_role, Length::Fill)
        .named("pixel.output")
        .press(Message::Command(Command::SetPixelOutput {
            channel: brush.channel,
            output: next_output,
        }));
    let clear = view::button_with(
        ctx,
        grana_i18n::pixel::clear_strokes(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("pixel.clear")
    .press(Message::Command(Command::ClearPixelStrokes {
        channel: brush.channel,
    }));
    let train = view::button_with(
        ctx,
        grana_i18n::pixel::train(language),
        Role::Filled,
        Length::Fill,
    )
    .named("pixel.train")
    .press(Message::Command(Command::TrainPixelClassifier {
        channel: brush.channel,
        fresh: false,
    }));
    let done = view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("pixel.done")
    .press(Message::DisarmPixel);
    let actions = ctx.button_group([clear, train, done]);
    let caption = view::caption(ctx, &detail);
    Some(view::card(
        ctx,
        8.0,
        vec![title, tools, radius, caption, output, actions],
    ))
}

fn filament_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let editor = state.workspace.filament?;
    let set = state.scene.objects.get(editor.set)?;
    let language = ctx.language();
    let names = crate::state::FilamentTool::ALL.map(|tool| tool.name(language));
    let tools = view::segmented_fill(
        ctx,
        "filament.tool",
        &names,
        editor.tool.index(),
        Message::SetFilamentTool,
    );
    let title = view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::object::edit_filaments(language),
        Some(set.name()),
    );
    let mut rows = vec![title, tools];
    if editor.tool.drawing() {
        rows.push(view::slider_event(
            ctx,
            "filament.radius",
            Some(grana_i18n::object::filament_radius(language)),
            editor.radius,
            0.05..=20.0,
            &grana_figure::value(
                editor.radius,
                grana_measure::Unit::length(state.scene.space()),
                2,
            ),
            Message::SetFilamentRadius,
        ));
    }
    let drafting =
        !state.workspace.filament_draft.is_empty() || state.workspace.filament_attach.is_some();
    if drafting {
        let valid = match state.workspace.filament_attach {
            Some(_) => !state.workspace.filament_draft.is_empty(),
            None => state.workspace.filament_draft.len() >= 2,
        };
        let cancel = view::button_with(
            ctx,
            grana_i18n::common::cancel(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named("filament.draft.cancel")
        .press(Message::CancelFilamentDraft);
        let finish = view::button_with(
            ctx,
            grana_i18n::common::done(language),
            Role::Filled,
            Length::Fill,
        )
        .named("filament.draft.done")
        .enabled(valid)
        .press(Message::FinishFilamentDraft);
        rows.push(ctx.button_group([cancel, finish]));
    } else {
        let done = view::button_with(
            ctx,
            grana_i18n::common::done(language),
            Role::Filled,
            Length::Fill,
        )
        .named("filament.done")
        .press(Message::DisarmFilament);
        rows.push(done);
    }
    Some(view::card(ctx, 8.0, rows))
}

fn spine_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let editor = state.workspace.spine?;
    let set = state.scene.objects.get(editor.set)?;
    let language = ctx.language();
    let title = view::card_title(
        ctx,
        Icon::Sparkles,
        grana_i18n::object::add_spine(language),
        Some(set.name()),
    );
    let done = view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("spine.done")
    .press(Message::DisarmSpine);
    Some(view::card(ctx, 8.0, vec![title, done]))
}

fn spot_card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Option<Element<'a, Message>> {
    let editor = state.workspace.spot?;
    let set = state.scene.objects.get(editor.set)?;
    let language = ctx.language();
    let names = crate::state::SpotTool::ALL.map(|tool| tool.name(language));
    let tools = view::segmented_fill(
        ctx,
        "spot.tool",
        &names,
        editor.tool.index(),
        Message::SetSpotTool,
    );
    let title = view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::object::edit_spots(language),
        Some(set.name()),
    );
    let radius = view::slider_event(
        ctx,
        "spot.radius",
        Some(grana_i18n::object::spot_radius(language)),
        editor.radius,
        0.05..=20.0,
        &grana_figure::value(
            editor.radius,
            grana_measure::Unit::length(state.scene.space()),
            2,
        ),
        Message::SetSpotRadius,
    );
    let done = view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("spot.done")
    .press(Message::DisarmSpot);
    Some(view::card(ctx, 8.0, vec![title, tools, radius, done]))
}

fn object_tools<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
) -> Element<'a, Message> {
    let language = ctx.language();
    let scene = state.scene;
    let mut children = vec![view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::workspace::object_tools(language),
        None,
    )];
    let mut any = false;
    let mut groups = Vec::new();
    let mut mask = Vec::new();
    for set in scene.objects.iter().filter(|set| {
        matches!(set.kind(), ObjectKind::Surfaces | ObjectKind::Cells)
            && set.detected() > 0
            && set.provenance().editing().is_none()
    }) {
        any = true;
        let id = set.id();
        let active = state.workspace.mask.is_some_and(|brush| brush.set == id);
        let label = format!(
            "{} · {}",
            grana_i18n::annotation::paint_mask(language),
            set.name()
        );
        mask.push(tool_button(
            ctx,
            &format!("edit.mask.{}", id.raw()),
            &label,
            active,
            if active {
                Message::DisarmMask
            } else {
                Message::ArmMask(id)
            },
        ));
    }
    if !mask.is_empty() {
        groups.push(grana_ui::column().gap(4.0).children(mask));
    }
    let mut pixel = Vec::new();
    for (index, entry) in scene.derived().iter().enumerate() {
        if entry.spec().operation().pixel_classifier().is_none() {
            continue;
        }
        any = true;
        let channel = scene.base_channels() + index;
        let name = scene
            .dataset
            .channels()
            .get(channel)
            .map_or("", |info| info.name());
        let active = state
            .workspace
            .pixel
            .is_some_and(|brush| brush.channel == channel);
        let label = format!("{} · {name}", grana_i18n::pixel::annotations(language));
        pixel.push(tool_button(
            ctx,
            &format!("edit.pixel.{channel}"),
            &label,
            active,
            if active {
                Message::DisarmPixel
            } else {
                Message::ArmPixel { channel }
            },
        ));
    }
    if !pixel.is_empty() {
        groups.push(grana_ui::column().gap(4.0).children(pixel));
    }
    let mut filaments = Vec::new();
    for set in scene
        .objects
        .iter()
        .filter(|set| set.kind() == ObjectKind::Filaments)
    {
        any = true;
        let id = set.id();
        let active = state
            .workspace
            .filament
            .is_some_and(|editor| editor.set == id);
        let verb = if set.detected() == 0 {
            grana_i18n::object::draw_filaments(language)
        } else {
            grana_i18n::object::edit_filaments(language)
        };
        let label = format!("{verb} · {}", set.name());
        filaments.push(tool_button(
            ctx,
            &format!("edit.filament.{}", id.raw()),
            &label,
            active,
            if active {
                Message::DisarmFilament
            } else {
                Message::ArmFilament(id)
            },
        ));
    }
    if !filaments.is_empty() {
        groups.push(grana_ui::column().gap(4.0).children(filaments));
    }
    let mut spines = Vec::new();
    for set in scene
        .objects
        .iter()
        .filter(|set| set.kind() == ObjectKind::Spines)
    {
        any = true;
        let id = set.id();
        let active = state.workspace.spine.is_some_and(|editor| editor.set == id);
        let label = format!(
            "{} · {}",
            grana_i18n::object::add_spine(language),
            set.name()
        );
        spines.push(tool_button(
            ctx,
            &format!("edit.spine.{}", id.raw()),
            &label,
            active,
            if active {
                Message::DisarmSpine
            } else {
                Message::ArmSpine(id)
            },
        ));
    }
    if !spines.is_empty() {
        groups.push(grana_ui::column().gap(4.0).children(spines));
    }
    let mut spots = Vec::new();
    for set in scene
        .objects
        .iter()
        .filter(|set| set.kind() == ObjectKind::Spots)
    {
        any = true;
        let id = set.id();
        let active = state.workspace.spot.is_some_and(|editor| editor.set == id);
        let label = format!(
            "{} · {}",
            grana_i18n::object::edit_spots(language),
            set.name()
        );
        spots.push(tool_button(
            ctx,
            &format!("edit.spot.{}", id.raw()),
            &label,
            active,
            if active {
                Message::DisarmSpot
            } else {
                Message::ArmSpot(id)
            },
        ));
    }
    if !spots.is_empty() {
        groups.push(grana_ui::column().gap(4.0).children(spots));
    }
    if !any {
        children.push(view::weak(ctx, grana_i18n::workspace::no_objects(language)));
    } else {
        children.push(grana_ui::column().gap(8.0).children(groups));
    }
    view::card(ctx, 8.0, children)
}

fn tool_button<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    label: &str,
    active: bool,
    message: Message,
) -> Element<'a, Message> {
    view::button_with(
        ctx,
        label,
        if active {
            Role::Tonal
        } else {
            Role::SurfaceHigh
        },
        Length::Fill,
    )
    .named(key)
    .press(message)
}
