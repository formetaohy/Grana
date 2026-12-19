use glam::Vec2;
use grana_figure::{self as overlay, Handle, Label, Viewport};
use grana_ui::{
    Align, BuildContext, Color, Corners, Edges, Element, Icon, IconStyle, Key, Layer, Length,
    Level, Rect, Role, State, TextStyle, icon,
};
use grana_volume::CalibrationOrigin;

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
                painter.scene_pane(*index, *quad, Corners::ZERO, [0.0, 0.0, 1.0, 1.0]);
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
        elements.push(overlay_view(state, layout, index, pane.stage().viewport()));
        if pane.camera().slice().is_none() {
            elements.extend(region_handles(
                state,
                layout,
                index,
                pane.stage().viewport(),
            ));
        }
        if gallery {
            elements.push(pane_chip(ctx, state, index, pane.stage().viewport()));
        }
    }
    elements.extend(recording_chip(ctx, layout, state));
    elements.extend(viewer_chip(ctx, layout, state));
    elements.extend(mask_bar(ctx, state, layout));
    elements.extend(pixel_bar(ctx, state, layout));
    elements.extend(annotation_bar(ctx, state, layout));
    elements.extend(filament_bar(ctx, state, layout));
    elements.extend(spine_bar(ctx, state, layout));
    elements.extend(spot_bar(ctx, state, layout));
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
    let name = NAMES[index.min(3)];
    let origin = viewport.min + Vec2::new(STAGE_INSET, STAGE_INSET);
    grana_ui::canvas(Length::Fixed(34.0), 20.0)
        .view((index, focused, name), move |_, painter, info| {
            let rect = info.rect;
            painter.rect(rect, Corners::capsule(), fill);
            painter.text_in(rect, name, TextStyle::new(font, tint), Align::Center);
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
    let origin = layout.safe.shrink(STAGE_INSET).min;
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
    let Some(brush) = state.workspace.mask else {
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
    let clear = crate::view::button_with(
        ctx,
        grana_i18n::common::clear(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("mask.clear")
    .press(Message::Command(grana_session::Command::ClearMask(
        brush.set,
    )));
    let done = crate::view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("mask.done")
    .press(Message::DisarmMask);
    rows.push(ctx.button_group([clear, done]));
    let width = 264.0;
    let height = 152.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width, height),
    );
    floating_bar(ctx, rect, rows)
}

fn pixel_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(brush) = state.workspace.pixel else {
        return Vec::new();
    };
    let Some(classifier) = state
        .scene
        .derived()
        .get(
            brush
                .channel
                .checked_sub(state.scene.base_channels())
                .unwrap_or(usize::MAX),
        )
        .and_then(|entry| entry.spec().operation().pixel_classifier())
    else {
        return Vec::new();
    };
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
    let tools = crate::view::segmented_fill(
        ctx,
        "pixel.class",
        &names,
        brush.class.index(classifier.classes().len()),
        Message::SetPixelClass,
    );
    let title = crate::view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::pixel::annotations(language),
        Some(name),
    );
    let radius = crate::view::slider_event(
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
        grana_scene::PixelOutput::Target => (
            grana_i18n::pixel::show_uncertainty(language),
            Role::SurfaceHigh,
            grana_scene::PixelOutput::Uncertainty,
        ),
        grana_scene::PixelOutput::Uncertainty => (
            grana_i18n::pixel::show_target(language),
            Role::Tonal,
            grana_scene::PixelOutput::Target,
        ),
    };
    let output = crate::view::button_with(ctx, output_label, output_role, Length::Fill)
        .named("pixel.output")
        .press(Message::Command(grana_session::Command::SetPixelOutput {
            channel: brush.channel,
            output: next_output,
        }));
    let clear = crate::view::button_with(
        ctx,
        grana_i18n::pixel::clear_strokes(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("pixel.clear")
    .press(Message::Command(
        grana_session::Command::ClearPixelStrokes {
            channel: brush.channel,
        },
    ));
    let train = crate::view::button_with(
        ctx,
        grana_i18n::pixel::train(language),
        Role::Filled,
        Length::Fill,
    )
    .named("pixel.train")
    .press(Message::Command(
        grana_session::Command::TrainPixelClassifier {
            channel: brush.channel,
            fresh: false,
        },
    ));
    let done = crate::view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("pixel.done")
    .press(Message::DisarmPixel);
    let actions = ctx.button_group([clear, train, done]);
    let rows = vec![
        title,
        tools,
        radius,
        crate::view::caption(ctx, &detail),
        output,
        actions,
    ];
    let width = 264.0;
    let height = 222.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width, height),
    );
    floating_bar(ctx, rect, rows)
}

fn floating_bar<'a>(
    ctx: &BuildContext<'_, Message>,
    rect: Rect,
    rows: Vec<Element<'a, Message>>,
) -> Vec<Element<'a, Message>> {
    let theme = ctx.theme();
    let surface = theme
        .surface(Role::Menu, State::Rest)
        .with_corners(Corners::all(theme.metrics.corner_xl()));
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

fn active_filament_index(
    state: &View<'_>,
    editor: crate::state::FilamentEditor,
    filaments: &grana_object::FilamentSet,
) -> Option<usize> {
    if let Some(selection) = state.scene.selection()
        && selection.set == editor.set
        && let grana_scene::Item::Object(id) = selection.item
        && let Some(index) = filaments.index_of(id)
    {
        return Some(index);
    }
    editor
        .object
        .filter(|index| *index < filaments.object_count())
}

fn annotation_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(tool) = state.workspace.annotation_tool.filter(|tool| tool.path()) else {
        return Vec::new();
    };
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
    let title = crate::view::card_title(ctx, Icon::Ruler, tool.name(language), Some(&detail));
    let cancel = crate::view::button_with(
        ctx,
        grana_i18n::common::cancel(language),
        Role::SurfaceHigh,
        Length::Fill,
    )
    .named("annotation.draft.cancel")
    .press(Message::CancelAnnotationDraft);
    let done = crate::view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("annotation.draft.done")
    .enabled(kind.is_some())
    .press(Message::FinishAnnotationDraft);
    let rows = vec![title, ctx.button_group([cancel, done])];
    let width: f32 = 340.0;
    let height: f32 = 96.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width.min(safe.width()), height),
    );
    floating_bar(ctx, rect, rows)
}

fn filament_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(editor) = state.workspace.filament else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(editor.set) else {
        return Vec::new();
    };
    let language = ctx.language();
    let names = crate::state::FilamentTool::ALL.map(|tool| tool.name(language));
    let tools = crate::view::segmented_fill(
        ctx,
        "filament.tool",
        &names,
        editor.tool.index(),
        Message::SetFilamentTool,
    );
    let title = crate::view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::object::edit_filaments(language),
        Some(set.name()),
    );
    let mut rows = vec![title, tools];
    let mut height = 128.0;
    if editor.tool.drawing() {
        let radius = crate::view::slider_event(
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
        );
        rows.push(radius);
        height += 40.0;
    }
    let drafting =
        !state.workspace.filament_draft.is_empty() || state.workspace.filament_attach.is_some();
    if drafting {
        let valid = match state.workspace.filament_attach {
            Some(_) => !state.workspace.filament_draft.is_empty(),
            None => state.workspace.filament_draft.len() >= 2,
        };
        let cancel = crate::view::button_with(
            ctx,
            grana_i18n::common::cancel(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named("filament.draft.cancel")
        .press(Message::CancelFilamentDraft);
        let finish = crate::view::button_with(
            ctx,
            grana_i18n::common::done(language),
            Role::Filled,
            Length::Fill,
        )
        .named("filament.draft.done")
        .enabled(valid)
        .press(Message::FinishFilamentDraft);
        rows.push(ctx.button_group([cancel, finish]));
        height += 44.0;
    } else {
        let done = crate::view::button_with(
            ctx,
            grana_i18n::common::done(language),
            Role::Filled,
            Length::Fill,
        )
        .named("filament.done")
        .press(Message::DisarmFilament);
        rows.push(done);
    }
    let width: f32 = 360.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width.min(safe.width()), height),
    );
    floating_bar(ctx, rect, rows)
}

fn spine_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(editor) = state.workspace.spine else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(editor.set) else {
        return Vec::new();
    };
    let language = ctx.language();
    let title = crate::view::card_title(
        ctx,
        Icon::Sparkles,
        grana_i18n::object::add_spine(language),
        Some(set.name()),
    );
    let done = crate::view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("spine.done")
    .press(Message::DisarmSpine);
    let rows = vec![title, done];
    let width: f32 = 280.0;
    let height = 96.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width.min(safe.width()), height),
    );
    floating_bar(ctx, rect, rows)
}

pub(crate) fn remote<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let title = grana_i18n::annotation::open_remote(ctx.language()).to_string();
    url_dialog(
        ctx,
        stage,
        open,
        "remote",
        &title,
        Message::CancelRemote,
        |text| Message::OpenRemote(text.to_string()),
    )
}

pub(crate) fn remote_batch<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let title = grana_i18n::batch::add_remote(ctx.language()).to_string();
    url_dialog(
        ctx,
        stage,
        open,
        "batch.remote",
        &title,
        Message::CancelBatchRemote,
        |text| Message::AddBatchRemote(text.to_string()),
    )
}

fn url_dialog<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    open: bool,
    key: &str,
    title: &str,
    cancel: Message,
    submit: fn(&str) -> Message,
) -> Vec<Element<'a, Message>> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let width = (stage.width() - 32.0).clamp(260.0, 400.0);
    let height = 96.0;
    let dialog_key = format!("{key}.dialog");
    let Some(sheet) = grana_ui::dialog::sheet(
        ctx,
        stage,
        Key::new(&dialog_key),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let backdrop = grana_ui::dialog::scrim(
        ctx,
        stage,
        &format!("{key}.scrim"),
        open,
        Layer::Popup,
        Some(cancel.clone()),
    );
    let head = grana_ui::dialog::header(
        ctx.theme(),
        Icon::Globe,
        title,
        None,
        &format!("{key}.close"),
        grana_i18n::common::cancel(language),
        Some(cancel.clone()),
    );
    let field_name = format!("{key}.url");
    let cancelled = cancel.clone();
    let field = grana_ui::widget::text_field(
        "",
        TextStyle::new(theme.font(Level::Body), palette.on_surface()),
        (sheet.rect.width() - 32.0).max(160.0),
        false,
    )
    .named(&field_name)
    .editing(open)
    .on_submit(submit)
    .on_cancel(move || cancelled.clone());
    let sheet_name = format!("{key}.sheet");
    let sheet_element = grana_ui::dialog::panel(
        sheet.rect,
        &sheet_name,
        sheet.surface,
        Edges::all(16.0),
        10.0,
        [head, field],
    );
    vec![backdrop, sheet_element]
}

pub(crate) fn calibration<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    const AXES: [&str; 3] = ["X", "Y", "Z"];
    let sheet = state.workspace.calibration.as_ref();
    let open = sheet.is_some_and(|sheet| sheet.open);
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let authoring = state.access.author();
    let width = (stage.width() - 64.0).clamp(420.0, 560.0);
    let height = 344.0;
    let Some(frame) = grana_ui::dialog::sheet(
        ctx,
        stage,
        Key::new("calibration.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let Some(sheet) = sheet else {
        return Vec::new();
    };
    let known = sheet.known();
    let values = sheet
        .fields
        .clone()
        .map(|text| crate::state::voxel_value(&text));
    let interval = crate::state::interval_value(&sheet.interval_field);
    let valid = values.iter().all(Option::is_some) && interval.is_some();
    let rect = frame.rect;
    let backdrop = grana_ui::dialog::scrim(
        ctx,
        stage,
        "calibration.scrim",
        sheet.open,
        Layer::Popup,
        Some(Message::DismissCalibration),
    );
    let symbol = if known.iter().all(|known| *known) {
        Icon::Ruler
    } else {
        Icon::Warning
    };
    let head = grana_ui::dialog::header(
        ctx.theme(),
        symbol,
        grana_i18n::inspector::voxel_size(language),
        None,
        "calibration.close",
        grana_i18n::common::close(language),
        Some(Message::DismissCalibration),
    );
    let detail = format!(
        "{} · {}×{}×{} · {}",
        sheet.name,
        sheet.extent[0],
        sheet.extent[1],
        sheet.extent[2],
        match sheet.origin {
            CalibrationOrigin::Metadata => grana_i18n::inspector::calibration_metadata(language),
            CalibrationOrigin::Project => grana_i18n::inspector::calibration_project(language),
            CalibrationOrigin::User => grana_i18n::inspector::calibration_user(language),
        }
    );
    let diagram_spacing = [0, 1, 2].map(|axis| values[axis].unwrap_or(sheet.spacing[axis]));
    let hover = sheet.hover;
    let font = theme.font(Level::Caption);
    let diagram = grana_ui::canvas(Length::Fixed(120.0), 120.0)
        .view(
            (diagram_spacing.map(f32::to_bits), known, hover),
            move |_, painter, info| {
                paint_voxel_cell(
                    painter,
                    info.rect,
                    diagram_spacing,
                    known,
                    hover,
                    palette,
                    font,
                );
            },
        )
        .named("calibration.cell");
    let field_width = (width - 40.0 - 120.0 - 16.0 - 16.0) / 3.0;
    let mut fields = Vec::with_capacity(3);
    for (axis, text) in sheet.fields.iter().enumerate() {
        let name = format!("calibration.{}", AXES[axis].to_ascii_lowercase());
        let active = hover == Some(axis);
        let color = if known[axis] {
            palette.on_surface()
        } else {
            palette.warning()
        };
        let style = TextStyle::new(theme.font(Level::Body), color);
        let field = grana_ui::widget::text_field(text, style, field_width, false)
            .key(Key::new(&name))
            .select_all()
            .enabled(authoring)
            .error(values[axis].is_none())
            .on_commit(move |text: &str| Message::SetVoxelField {
                axis,
                text: text.to_string(),
            });
        let known_axis = known[axis];
        let dim = hover.is_some() && !active;
        let ruler = grana_ui::canvas(Length::Fixed(field_width), 8.0).view(
            (known_axis, active, dim),
            move |_, painter, info| {
                paint_provenance(painter, info.rect, known_axis, active, dim, palette);
            },
        );
        let label_style = TextStyle::new(
            font,
            if active {
                palette.on_surface()
            } else if known[axis] {
                palette.on_surface_variant()
            } else {
                palette.warning()
            },
        );
        fields.push(
            grana_ui::column()
                .width(Length::Fixed(field_width))
                .gap(4.0)
                .hit_target()
                .on_hover(move |inside| Message::CalibrationHover { axis, inside })
                .children([
                    grana_ui::canvas(Length::Fill, 16.0).view(
                        (axis, known[axis], active),
                        move |_, painter, info| {
                            painter.text_in(info.rect, AXES[axis], label_style, Align::Center);
                        },
                    ),
                    field,
                    ruler,
                ]),
        );
    }
    let body = grana_ui::row().gap(16.0).align(Align::Center).children([
        diagram,
        grana_ui::row()
            .width(Length::Fill)
            .gap(8.0)
            .children(fields),
    ]);
    let interval_field = grana_ui::widget::text_field(
        &sheet.interval_field,
        TextStyle::new(theme.font(Level::Body), palette.on_surface()),
        116.0,
        false,
    )
    .key(Key::new("calibration.interval"))
    .select_all()
    .enabled(authoring)
    .error(interval.is_none())
    .on_commit(|text: &str| Message::SetIntervalField {
        text: text.to_string(),
    });
    let span = grana_i18n::inspector::frame_span(
        language,
        sheet.frames as f32 * interval.unwrap_or(sheet.interval),
    );
    let interval_row = grana_ui::row().gap(8.0).align(Align::Center).children([
        crate::view::caption(ctx, grana_i18n::inspector::frame_interval(language)),
        interval_field,
        crate::view::caption(ctx, "s"),
        crate::view::caption(ctx, &span),
    ]);
    let actions = grana_ui::row().gap(8.0).children([
        crate::view::button_with(
            ctx,
            grana_i18n::common::cancel(language),
            Role::SurfaceHigh,
            Length::Fill,
        )
        .named("calibration.dismiss")
        .press(Message::DismissCalibration),
        crate::view::button_with(
            ctx,
            grana_i18n::common::apply(language),
            Role::Filled,
            Length::Fill,
        )
        .named("calibration.apply")
        .press(Message::ApplyCalibration)
        .enabled(valid && authoring),
    ]);
    let sheet_element = grana_ui::dialog::panel(
        rect,
        "calibration.sheet",
        frame.surface,
        Edges::all(20.0),
        14.0,
        [
            head,
            crate::view::caption(ctx, &detail),
            body,
            interval_row,
            actions,
        ],
    );
    vec![backdrop, sheet_element]
}

pub(crate) fn unmix<'a>(
    ctx: &mut BuildContext<'_, Message>,
    stage: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    const NAME_WIDTH: f32 = 140.0;
    const COEFFICIENT_WIDTH: f32 = 52.0;
    const REMOVE_WIDTH: f32 = 30.0;
    const CELL_GAP: f32 = 6.0;
    const ROW_HEIGHT: f32 = 30.0;
    const ROW_GAP: f32 = 8.0;
    let sheet = state.workspace.unmix.as_ref();
    let open = sheet.is_some_and(|sheet| sheet.open);
    let theme = *ctx.theme();
    let palette = theme.palette;
    let language = ctx.language();
    let authoring = state.access.author();
    let base = state.scene.base_channels();
    let matrix =
        NAME_WIDTH + REMOVE_WIDTH + base as f32 * COEFFICIENT_WIDTH + (base + 1) as f32 * CELL_GAP;
    let width = (matrix + 40.0).clamp(360.0, (stage.width() - 64.0).max(360.0));
    let rows_count = sheet.map_or(2, |sheet| sheet.dyes.len());
    let content = rows_count as f32 * ROW_HEIGHT + rows_count.saturating_sub(1) as f32 * ROW_GAP;
    let listed = content.min(232.0);
    let height = 40.0 + 22.0 + 22.0 + listed + 44.0 + 92.0;
    let Some(frame) = grana_ui::dialog::sheet(
        ctx,
        stage,
        Key::new("unmix.dialog"),
        open,
        Vec2::new(width, height),
    ) else {
        return Vec::new();
    };
    let Some(sheet) = sheet else {
        return Vec::new();
    };
    let rect = frame.rect;
    let backdrop = grana_ui::dialog::scrim(
        ctx,
        stage,
        "unmix.scrim",
        sheet.open,
        Layer::Popup,
        Some(Message::CancelUnmix),
    );
    let head = grana_ui::dialog::header(
        ctx.theme(),
        Icon::Channel,
        grana_i18n::inspector::unmix_channels(language),
        None,
        "unmix.close",
        grana_i18n::common::close(language),
        Some(Message::CancelUnmix),
    );
    let font = theme.font(Level::Caption);
    let mut headings = Vec::with_capacity(base + 2);
    headings.push(
        grana_ui::canvas(Length::Fixed(NAME_WIDTH), 16.0).view_static(move |painter, info| {
            painter.text_in(
                info.rect,
                grana_i18n::inspector::dye(language),
                TextStyle::new(font, palette.on_surface_variant()),
                Align::Center,
            );
        }),
    );
    for channel in 0..base {
        let info = &state.scene.dataset.channels()[channel];
        let tint = Color::from_rgb_f32(info.tint());
        let dot = grana_ui::canvas(Length::Fixed(COEFFICIENT_WIDTH), 16.0)
            .view(tint, move |_, painter, info| {
                let rect = Rect::from_center_size(info.rect.center(), Vec2::splat(8.0));
                painter.rect(rect, Corners::capsule(), tint);
            })
            .key(Key::index("unmix.head", channel))
            .tooltip(info.name());
        headings.push(dot);
    }
    headings.push(grana_ui::canvas(Length::Fixed(REMOVE_WIDTH), 16.0).view_static(|_, _| {}));
    let header = grana_ui::row()
        .gap(CELL_GAP)
        .align(Align::Center)
        .children(headings);
    let duplicates = sheet.dyes.iter().enumerate().any(|(index, row)| {
        sheet.dyes[..index]
            .iter()
            .any(|earlier| earlier.name.trim() == row.name.trim())
    });
    let named = sheet.dyes.iter().all(|row| !row.name.trim().is_empty());
    let mut rows = Vec::with_capacity(sheet.dyes.len());
    let mut coefficients = true;
    for (dye, row) in sheet.dyes.iter().enumerate() {
        let mut cells = Vec::with_capacity(base + 2);
        let repeated = sheet
            .dyes
            .iter()
            .enumerate()
            .any(|(other, held)| other != dye && held.name.trim() == row.name.trim());
        let name_valid = !row.name.trim().is_empty() && !repeated;
        let name = grana_ui::widget::text_field(
            &row.name,
            TextStyle::new(theme.font(Level::Body), palette.on_surface()),
            NAME_WIDTH,
            false,
        )
        .key(Key::index("unmix.dye", dye))
        .select_all()
        .enabled(authoring)
        .error(!name_valid)
        .on_commit(move |text: &str| Message::SetUnmixDyeName {
            dye,
            text: text.to_string(),
        });
        cells.push(name);
        for channel in 0..base {
            let text = row.fields.get(channel).map_or("", String::as_str);
            let parsed = text
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite());
            coefficients &= parsed.is_some();
            let field = grana_ui::widget::text_field(
                text,
                TextStyle::new(theme.font(Level::Monospace), palette.on_surface()),
                COEFFICIENT_WIDTH,
                false,
            )
            .key(Key::new(format!("unmix.weight.{dye}.{channel}")))
            .select_all()
            .enabled(authoring)
            .error(parsed.is_none())
            .on_commit(move |text: &str| Message::SetUnmixCoefficient {
                dye,
                channel,
                text: text.to_string(),
            });
            cells.push(field);
        }
        let remove = crate::view::icon_button(
            ctx,
            &format!("unmix.remove.{dye}"),
            Icon::Trash,
            28.0,
            Role::SurfaceHigh,
            grana_i18n::inspector::remove_dye(language),
            Message::RemoveUnmixDye(dye),
        )
        .enabled(authoring && sheet.dyes.len() > 2);
        cells.push(remove);
        rows.push(
            grana_ui::row()
                .gap(CELL_GAP)
                .align(Align::Center)
                .children(cells),
        );
    }
    let body = grana_ui::widget::scroll_list(
        Key::new("unmix.rows"),
        Length::Fixed(listed),
        Some(content),
        ROW_GAP,
        rows,
    );
    let enough = sheet.dyes.len() >= 2 && sheet.dyes.len() <= base;
    let valid = coefficients && named && !duplicates && enough;
    let footer = grana_ui::row()
        .gap(CELL_GAP)
        .align(Align::Center)
        .children([
            crate::view::button_with(
                ctx,
                grana_i18n::inspector::add_dye(language),
                Role::SurfaceHigh,
                Length::Fixed(110.0),
            )
            .named("unmix.add")
            .press(Message::AddUnmixDye)
            .enabled(authoring && sheet.dyes.len() < base),
            crate::view::button_with(
                ctx,
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                Length::Fill,
            )
            .named("unmix.dismiss")
            .press(Message::CancelUnmix),
            crate::view::button_with(
                ctx,
                grana_i18n::common::apply(language),
                Role::Filled,
                Length::Fill,
            )
            .named("unmix.apply")
            .press(Message::ApplyUnmix)
            .enabled(valid && authoring),
        ]);
    let detail = state.scene.dataset.name().to_string();
    let sheet_element = grana_ui::dialog::panel(
        rect,
        "unmix.sheet",
        frame.surface,
        Edges::all(20.0),
        12.0,
        [
            head,
            crate::view::caption(ctx, &detail),
            header,
            body,
            footer,
        ],
    );
    vec![backdrop, sheet_element]
}

fn paint_voxel_cell(
    painter: &mut grana_ui::Painter,
    rect: Rect,
    spacing: [f32; 3],
    known: [bool; 3],
    hover: Option<usize>,
    palette: grana_ui::Palette,
    font: grana_ui::TypeStyle,
) {
    let largest = spacing.iter().copied().fold(0.0f32, f32::max).max(1.0e-6);
    let ratio = spacing.map(|value| (value / largest).clamp(0.05, 1.0));
    let depth = Vec2::new(0.62, -0.42);
    let reach = Vec2::new(ratio[0] + ratio[2] * depth.x, ratio[1] - ratio[2] * depth.y);
    let margin = 26.0;
    let scale = ((rect.width() - margin) / reach.x).min((rect.height() - margin) / reach.y);
    let scale = scale.max(8.0);
    let lengths = Vec2::new(ratio[0] * scale, ratio[1] * scale);
    let depth_length = ratio[2] * scale;
    let extent = reach * scale;
    let origin = Vec2::new(
        rect.center().x - extent.x * 0.5,
        rect.center().y + extent.y * 0.5,
    );
    let corner = |x: f32, y: f32, z: f32| {
        origin
            + Vec2::new(x * lengths.x, 0.0)
            + Vec2::new(0.0, -y * lengths.y)
            + depth * (z * depth_length)
    };
    let faint = palette.outline_variant().with_alpha(0.55);
    let coordinate = |flag: bool| f32::from(u8::from(flag));
    for vertex in 0..8u8 {
        let bits = [0, 1, 2].map(|axis| vertex & (1u8 << axis) != 0);
        for axis in 0..3 {
            if bits[axis] {
                continue;
            }
            let mut end = bits;
            end[axis] = true;
            painter.segment(
                corner(
                    coordinate(bits[0]),
                    coordinate(bits[1]),
                    coordinate(bits[2]),
                ),
                corner(coordinate(end[0]), coordinate(end[1]), coordinate(end[2])),
                1.0,
                faint,
            );
        }
    }
    for axis in 0..3 {
        let mut end = [false; 3];
        end[axis] = true;
        let tip = corner(coordinate(end[0]), coordinate(end[1]), coordinate(end[2]));
        let active = hover == Some(axis);
        let color = if known[axis] {
            palette.primary()
        } else {
            palette.warning()
        };
        let color = if hover.is_some() && !active {
            color.with_alpha(0.4)
        } else {
            color
        };
        if active {
            painter.segment(origin, tip, 10.0, color.with_alpha(0.22));
        }
        let width = if active { 3.2 } else { 2.0 };
        if known[axis] {
            painter.segment(origin, tip, width, color);
            let direction = (tip - origin).normalize_or_zero();
            let perpendicular =
                Vec2::new(-direction.y, direction.x) * if active { 5.0 } else { 4.0 };
            for point in [origin, tip] {
                painter.segment(
                    point - perpendicular,
                    point + perpendicular,
                    width * 0.75,
                    color,
                );
            }
        } else {
            dashed(painter, origin, tip, width, color);
        }
        let anchor = match axis {
            0 => Vec2::new(tip.x - 4.0, tip.y + 5.0),
            1 => Vec2::new(tip.x - 12.0, tip.y - 6.0),
            _ => Vec2::new(tip.x + 5.0, tip.y - 2.0),
        };
        let label = if active { palette.on_surface() } else { color };
        painter.text_at(anchor, ["X", "Y", "Z"][axis], TextStyle::new(font, label));
    }
}

fn paint_provenance(
    painter: &mut grana_ui::Painter,
    rect: Rect,
    known: bool,
    active: bool,
    dim: bool,
    palette: grana_ui::Palette,
) {
    let rect = rect.shrink2(Vec2::new(4.0, 0.0));
    let y = rect.center().y;
    let from = Vec2::new(rect.min.x, y);
    let to = Vec2::new(rect.max.x, y);
    let alpha = if dim { 0.35 } else { 1.0 };
    let width = if active { 2.2 } else { 1.5 };
    if !known {
        dashed(
            painter,
            from,
            to,
            width,
            palette.warning().with_alpha(alpha),
        );
        return;
    }
    let color = palette.primary().with_alpha(alpha);
    painter.segment(from, to, width, color);
    let cap = if active { 5.0 } else { 4.0 };
    for point in [from, to] {
        painter.segment(
            Vec2::new(point.x, y - cap),
            Vec2::new(point.x, y + cap),
            width,
            color,
        );
    }
    let tick = if active { 2.6 } else { 2.0 };
    for step in 1..5 {
        let x = from.x + (to.x - from.x) * step as f32 / 5.0;
        painter.segment(
            Vec2::new(x, y - tick),
            Vec2::new(x, y + tick),
            if active { 1.4 } else { 1.0 },
            color.with_alpha(alpha * if active { 0.9 } else { 0.7 }),
        );
    }
}

fn dashed(painter: &mut grana_ui::Painter, from: Vec2, to: Vec2, width: f32, color: Color) {
    const DASH: f32 = 5.0;
    const GAP: f32 = 4.0;
    let length = (to - from).length();
    if length <= 0.0 {
        return;
    }
    let mut offset = 0.0;
    while offset < length {
        let end = (offset + DASH).min(length);
        painter.segment(
            from.lerp(to, offset / length),
            from.lerp(to, end / length),
            width,
            color,
        );
        offset += DASH + GAP;
    }
}

fn spot_bar<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    layout: &Layout,
) -> Vec<Element<'a, Message>> {
    let Some(editor) = state.workspace.spot else {
        return Vec::new();
    };
    let Some(set) = state.scene.objects.get(editor.set) else {
        return Vec::new();
    };
    let language = ctx.language();
    let names = crate::state::SpotTool::ALL.map(|tool| tool.name(language));
    let tools = crate::view::segmented_fill(
        ctx,
        "spot.tool",
        &names,
        editor.tool.index(),
        Message::SetSpotTool,
    );
    let title = crate::view::card_title(
        ctx,
        Icon::Pencil,
        grana_i18n::object::edit_spots(language),
        Some(set.name()),
    );
    let radius = crate::view::slider_event(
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
    let done = crate::view::button_with(
        ctx,
        grana_i18n::common::done(language),
        Role::Filled,
        Length::Fill,
    )
    .named("spot.done")
    .press(Message::DisarmSpot);
    let rows = vec![title, tools, radius, done];
    let width: f32 = 280.0;
    let height = 160.0;
    let safe = layout.safe.shrink(STAGE_INSET);
    let rect = Rect::from_min_size(
        Vec2::new(safe.min.x, (safe.max.y - height).max(safe.min.y)),
        Vec2::new(width.min(safe.width()), height),
    );
    floating_bar(ctx, rect, rows)
}

fn viewport<'a>(
    state: &'a View<'a>,
    camera: &'a grana_display::Camera,
    rect: Rect,
    safe: Rect,
    labels: &'a [Label],
    annotations: &'a [grana_figure::AnnotationItem],
    filament: Option<&'a grana_figure::FilamentOverlay<'a>>,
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
        pending: state.workspace.annotation_pending,
        pending_extra: state.workspace.annotation_extra,
        draft: &state.workspace.annotation_draft,
        draft_closed: state.workspace.annotation_tool
            == Some(crate::state::AnnotationTool::Contour),
        preview,
        filament,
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
    pending_extra: [u32; 4],
    draft: u64,
    preview: u64,
    filament: u64,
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
            pending: state.workspace.annotation_pending.map_or([0; 4], |at| {
                [at[0].to_bits(), at[1].to_bits(), at[2].to_bits(), 1]
            }),
            pending_extra: state.workspace.annotation_extra.map_or([0; 4], |at| {
                [at[0].to_bits(), at[1].to_bits(), at[2].to_bits(), 1]
            }),
            draft: draft_stamp(state),
            preview: preview_stamp(state),
            filament: filament_stamp(state),
            language: state.workspace.language,
            pane,
        }
    }
}

fn filament_stamp(state: &View<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if let Some(editor) = state.workspace.filament {
        editor.set.raw().hash(&mut hasher);
        editor.tool.index().hash(&mut hasher);
        editor.object.hash(&mut hasher);
        editor
            .pending
            .map(|(at, radius)| (at.map(f32::to_bits), radius.to_bits()))
            .hash(&mut hasher);
        editor.radius.to_bits().hash(&mut hasher);
        if let Some(hover) = editor.hover {
            hover.object.hash(&mut hasher);
            hover.branch.hash(&mut hasher);
            hover.point.map(|at| at.map(f32::to_bits)).hash(&mut hasher);
            hover.radius.map(f32::to_bits).hash(&mut hasher);
            hover
                .target
                .map(|at| at.map(f32::to_bits))
                .hash(&mut hasher);
        }
    }
    if let Some((set, object, branch)) = state.workspace.filament_branch {
        set.raw().hash(&mut hasher);
        object.hash(&mut hasher);
        branch.hash(&mut hasher);
    }
    for point in &state.workspace.filament_draft {
        point.map(f32::to_bits).hash(&mut hasher);
    }
    if let Some((_, at)) = state.workspace.filament_attach {
        at.map(f32::to_bits).hash(&mut hasher);
    }
    if let Some(spine) = state.workspace.spine {
        spine.set.raw().hash(&mut hasher);
        spine
            .base
            .map(|(base, radius)| (base.map(f32::to_bits), radius.to_bits()))
            .hash(&mut hasher);
        spine
            .target
            .map(|target| target.map(f32::to_bits))
            .hash(&mut hasher);
    }
    hasher.finish()
}

fn draft_stamp(state: &View<'_>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    state
        .workspace
        .annotation_tool
        .is_some_and(crate::state::AnnotationTool::path)
        .hash(&mut hasher);
    for point in &state.workspace.annotation_draft {
        for value in point {
            value.to_bits().hash(&mut hasher);
        }
    }
    hasher.finish()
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

fn overlay_view<'a>(
    state: &'a View<'a>,
    layout: &Layout,
    pane: usize,
    rect: Rect,
) -> Element<'a, Message> {
    let camera = state.panes.pane(pane).camera();
    let safe = pane_safe(state, layout, rect);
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
            let editor = state.workspace.filament;
            let filament_branches = editor.and_then(|editor| {
                let set = state.scene.objects.get(editor.set)?;
                let frame = set.frame_handle(state.scene.time())?;
                let frame = frame.resident_frame()?;
                let grana_scene::ObjectFrame::Filaments(filaments) = frame else {
                    return None;
                };
                let index = active_filament_index(state, editor, filaments)?;
                let object_id = filaments.id(index)?;
                let branches = filaments.skeletons().get(index)?.branches()?;
                Some((object_id, index, branches))
            });
            let empty_branches: [grana_object::SkeletonBranch; 0] = [];
            let filament = editor.map(|editor| {
                let (selected, hover, marker) = match filament_branches.as_ref() {
                    Some((object_id, index, _)) => {
                        let selected = state
                            .workspace
                            .filament_branch
                            .filter(|(set, object, _)| *set == editor.set && *object == *object_id)
                            .map(|(_, _, branch)| branch);
                        let hover = editor.hover.filter(|hover| hover.object == Some(*index));
                        (
                            selected,
                            hover.and_then(|hover| hover.branch),
                            hover.and_then(|hover| hover.point),
                        )
                    }
                    None => (None, None, None),
                };
                grana_figure::FilamentOverlay {
                    branches: filament_branches
                        .as_ref()
                        .map_or(&empty_branches[..], |(_, _, branches)| branches.branches()),
                    selected,
                    hover,
                    marker,
                    preview: editor
                        .pending
                        .map(|(base, _)| base)
                        .zip(editor.hover.and_then(|hover| hover.target)),
                    draft: &state.workspace.filament_draft,
                    anchor: state.workspace.filament_attach.map(|(_, at)| at),
                    target: editor.hover.and_then(|hover| hover.target),
                }
            });
            let spine = if filament.is_some() {
                None
            } else {
                state.workspace.spine.and_then(|editor| {
                    let (base, _) = editor.base?;
                    Some(grana_figure::FilamentOverlay {
                        branches: &empty_branches,
                        selected: None,
                        hover: None,
                        marker: Some(base),
                        preview: editor.target.map(|target| (base, target)),
                        draft: &[],
                        anchor: None,
                        target: None,
                    })
                })
            };
            let viewport = viewport(
                state,
                camera,
                rect,
                safe,
                labels,
                &annotations,
                filament.as_ref().or(spine.as_ref()),
            );
            overlay::paint(painter, &viewport);
        })
        .key(Key::index("stage.overlay", pane))
        .at(rect)
        .layer(Layer::Content)
}

fn pane_safe(state: &View<'_>, layout: &Layout, rect: Rect) -> Rect {
    match state.panes.gallery() {
        true => rect.shrink(STAGE_INSET),
        false => layout.safe.shrink(STAGE_INSET),
    }
}

fn region_handles<'a>(
    state: &'a View<'a>,
    layout: &Layout,
    pane: usize,
    rect: Rect,
) -> Vec<Element<'a, Message>> {
    let labels: [Label; 0] = [];
    let annotations: [grana_figure::AnnotationItem; 0] = [];
    let camera = state.panes.pane(pane).camera();
    let viewport = viewport(
        state,
        camera,
        rect,
        pane_safe(state, layout, rect),
        &labels,
        &annotations,
        None,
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
    let origin = layout.safe.shrink(STAGE_INSET).min;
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
