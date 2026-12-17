use glam::Vec2;
use grana_scene::{AnnotationTag, ObjectKind, ObjectSet, ObjectSetId};
use grana_session::{Command, Export, MeshFormat, MeshScope, MeshView};
use grana_ui::{
    Align, BuildContext, Corners, Cursor, Edges, Element, Fill, Icon, IconStyle, Key, Layer,
    Length, Level, Rect, Role, State, Surface, TextStyle, icon,
};

use crate::message::Message;
use crate::state::{ExportTab, View, Workspace};

const WIDTH: f32 = 860.0;
const HEIGHT: f32 = 540.0;
const GUTTER: f32 = 24.0;
const PADDING: f32 = 28.0;
const HEADER_GAP: f32 = 20.0;
const CLOSE: f32 = 40.0;
const RAIL_WIDTH: f32 = 190.0;
const RAIL_ITEM: f32 = 46.0;
const RAIL_INSET: f32 = 14.0;
const RAIL_GAP: f32 = 10.0;
const RAIL_ICON: f32 = 20.0;
const RAIL_ITEM_GAP: f32 = 4.0;
const PANE_GAP: f32 = 24.0;
const PANE_TAIL: f32 = 8.0;
const SECTION_GAP: f32 = 16.0;
const SHEET_RADIUS: f32 = 28.0;
const ROW_GAP: f32 = 8.0;
const LABEL_WIDTH: f32 = 116.0;
const CONTROL_WIDTH: f32 = 148.0;
const IMAGE_WIDTHS: [u32; 5] = [0, 1280, 1920, 2560, 3840];
const MOVIE_WIDTHS: [u32; 4] = [1280, 1920, 2560, 3840];
const MESH_FORMATS: [MeshFormat; 3] = [MeshFormat::Obj, MeshFormat::Stl, MeshFormat::Glb];

pub(crate) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    full: Rect,
    state: &'a View<'a>,
) -> Vec<Element<'a, Message>> {
    let open = state.workspace.export_panel.open;
    let size = Vec2::new(
        WIDTH.min((full.width() - 2.0 * GUTTER).max(1.0)),
        HEIGHT.min((full.height() - 2.0 * GUTTER).max(1.0)),
    );
    let Some(sheet) = crate::dialog::sheet(ctx, full, Key::new("export.dialog"), open, size) else {
        return Vec::new();
    };
    let theme = *ctx.theme();
    let scrim = crate::dialog::scrim(
        ctx,
        full,
        "export.scrim",
        open,
        Layer::Popup,
        Some(Message::SetExportPanel(None)),
    );
    let header = header(ctx, open);
    let navigation = navigation(ctx, state.workspace, open);
    let content = content(ctx, state, open);
    let body = grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fill)
        .gap(PANE_GAP)
        .children([navigation, content]);
    let mut surface = theme.surface(Role::Dialog, State::Rest);
    surface.fill = Fill::Solid(theme.palette.surface_container_low());
    surface.corners = Corners::all(SHEET_RADIUS);
    let dialog = grana_ui::column()
        .at(sheet.rect)
        .named("export.sheet")
        .background(surface)
        .padding(Edges::all(PADDING))
        .gap(HEADER_GAP)
        .clipped()
        .layer(Layer::Popup)
        .blocks_pointer()
        .modal()
        .children([header, body]);
    vec![scrim, dialog]
}

fn header<'a>(ctx: &mut BuildContext<'_, Message>, open: bool) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let title = ctx
        .text(
            grana_i18n::export::title(ctx.language()),
            TextStyle::new(theme.font(Level::Display), theme.palette.on_surface()),
        )
        .width(Length::Fill);
    let close = ctx
        .icon_button(
            Icon::Close,
            CLOSE,
            Role::SurfaceHigh,
            grana_i18n::export::close(ctx.language()),
        )
        .named("export.close");
    let close = if open {
        close.press(Message::SetExportPanel(None))
    } else {
        close
    };
    grana_ui::row()
        .width(Length::Fill)
        .height(Length::Fixed(CLOSE))
        .align(Align::Center)
        .children([title, close])
}

fn navigation<'a>(
    ctx: &mut BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Element<'a, Message> {
    let mut items = Vec::with_capacity(ExportTab::ALL.len());
    for (index, tab) in ExportTab::ALL.into_iter().enumerate() {
        items.push(nav_item(
            ctx,
            index,
            tab,
            tab == workspace.export_panel.tab,
            open,
        ));
    }
    grana_ui::column()
        .width(Length::Fixed(RAIL_WIDTH))
        .height(Length::Fill)
        .gap(RAIL_ITEM_GAP)
        .children(items)
}

fn nav_item<'a>(
    ctx: &mut BuildContext<'_, Message>,
    index: usize,
    tab: ExportTab,
    selected: bool,
    open: bool,
) -> Element<'a, Message> {
    let theme = *ctx.theme();
    let palette = theme.palette;
    let corners = Corners::capsule();
    let color = if selected {
        palette.on_secondary_container()
    } else {
        palette.on_surface_variant()
    };
    let base = if selected {
        Surface::fill(palette.secondary_container()).with_corners(corners)
    } else {
        Surface::NONE
    };
    let hover = Surface::fill(if selected {
        palette
            .secondary_container()
            .lerp(palette.on_secondary_container(), 0.08)
    } else {
        palette.surface_container_high()
    })
    .with_corners(corners);
    let symbol = ctx.icon(
        tab.symbol(),
        RAIL_ICON,
        color,
        if selected {
            IconStyle::FILLED
        } else {
            IconStyle::REGULAR
        },
    );
    let label = ctx.text(
        tab.name(ctx.language()),
        TextStyle::new(theme.font(Level::Title), color),
    );
    let item = grana_ui::row()
        .key(Key::index("export.tab", index))
        .width(Length::Fill)
        .height(Length::Fixed(RAIL_ITEM))
        .padding(Edges::symmetric(RAIL_INSET, 0.0))
        .gap(RAIL_GAP)
        .align(Align::Center)
        .background(base)
        .hover_highlight(hover)
        .cursor(Cursor::Pointing)
        .focus_ring(corners)
        .children([symbol, label]);
    if open {
        item.press(Message::SetExportPanel(Some(tab)))
    } else {
        item
    }
}

fn content<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Element<'a, Message> {
    let tab = state.workspace.export_panel.tab;
    let sections = match tab {
        ExportTab::View => view_tab(ctx, state, open),
        ExportTab::Objects => objects_tab(ctx, state, open),
        ExportTab::Tables => tables_tab(ctx, state, open),
        ExportTab::Project => project_tab(ctx, state, open),
    };
    let scroll = match tab {
        ExportTab::View => "export.scroll.view",
        ExportTab::Objects => "export.scroll.objects",
        ExportTab::Tables => "export.scroll.tables",
        ExportTab::Project => "export.scroll.project",
    };
    grana_ui::column()
        .key(Key::new(scroll))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Edges {
            left: 0.0,
            top: 0.0,
            right: PANE_TAIL,
            bottom: 0.0,
        })
        .clipped()
        .scroll(grana_ui::Axis::Column, Length::Fill, None)
        .children([grana_ui::column()
            .width(Length::Fill)
            .gap(SECTION_GAP)
            .children(sections)])
}

fn view_tab<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let theme = *ctx.theme();
    let export = state.export;
    let running = state.io.exporting;
    let idle = open && running.is_none();
    let viewport = state.stage.viewport();
    let stage_width = viewport.width().max(1.0);
    let stage_height = viewport.height().max(1.0);
    let image_labels = IMAGE_WIDTHS
        .iter()
        .map(|width| match *width {
            0 => grana_i18n::export::native_screen(language).to_string(),
            width => grana_i18n::export::image_width(language, width),
        })
        .collect::<Vec<_>>();
    let image_selected = IMAGE_WIDTHS
        .iter()
        .position(|width| *width == export.image)
        .unwrap_or(0);
    let width = combo(
        ctx,
        "export.image.width",
        CONTROL_WIDTH,
        image_selected,
        &image_labels,
        move |index| match IMAGE_WIDTHS.get(index) {
            Some(width) => Message::SetExport(Export {
                image: *width,
                ..export
            }),
            None => Message::Noop,
        },
    );
    let width_row = form_row(ctx, grana_i18n::export::width(language), width);
    let transparent = grana_ui::widget::toggle_row(
        &theme,
        grana_i18n::export::transparent(language),
        export.transparent,
    )
    .named("export.transparent")
    .on_toggle(move |value| {
        Message::SetExport(Export {
            transparent: value,
            ..export
        })
    });
    let still_actions = vec![
        action(
            ctx,
            "export.image.save",
            grana_i18n::export::save_image(language),
            Role::Filled,
            idle,
            Message::Command(Command::SaveSnapshot),
        ),
        action(
            ctx,
            "export.image.figure",
            grana_i18n::export::save_figure(language),
            Role::SurfaceHigh,
            idle,
            Message::Command(Command::SaveFigure),
        ),
    ];
    let still_buttons = buttons(ctx, "export.image.actions", still_actions);
    let mut stills = vec![width_row, transparent, still_buttons];
    if let Some(message) = state.io.export_message.as_ref() {
        let weak = ctx.weak(message);
        stills.push(weak);
    }
    let still_detail = grana_i18n::export::image_width(
        language,
        match export.image {
            0 => (stage_width * ctx.scale()).round() as u32,
            width => width,
        },
    );
    let stills = card(
        ctx,
        "export.image",
        Icon::Camera,
        grana_i18n::export::image(language),
        Some(&still_detail),
        stills,
    );
    let movie_labels = MOVIE_WIDTHS
        .iter()
        .map(|width| grana_i18n::export::image_width(language, *width))
        .collect::<Vec<_>>();
    let movie_selected = MOVIE_WIDTHS
        .iter()
        .position(|width| *width == export.movie)
        .unwrap_or(1);
    let movie_width = combo(
        ctx,
        "export.movie.width",
        CONTROL_WIDTH,
        movie_selected,
        &movie_labels,
        move |index| match MOVIE_WIDTHS.get(index) {
            Some(width) => Message::SetExport(Export {
                movie: *width,
                ..export
            }),
            None => Message::Noop,
        },
    );
    let movie_width_row = form_row(ctx, grana_i18n::export::width(language), movie_width);
    let movie_detail = format!(
        "{} × {}",
        export.movie,
        even((export.movie as f32 * stage_height / stage_width).round() as u32)
    );
    let mut movies = vec![movie_width_row];
    match running {
        Some((frame, total)) => {
            let progress = ctx.progress(frame as f32 / total.max(1) as f32, 160.0);
            let caption = ctx.caption(&grana_i18n::export::exporting_frames(
                language, frame, total,
            ));
            let cancel = action(
                ctx,
                "export.movie.cancel",
                grana_i18n::common::cancel(language),
                Role::SurfaceHigh,
                open,
                Message::Command(Command::CancelExport),
            );
            movies.push(
                grana_ui::row()
                    .width(Length::Fill)
                    .gap(ROW_GAP)
                    .align(Align::Center)
                    .children([progress, caption, cancel]),
            );
        }
        None => {
            let ready = open && state.io.frames > 0;
            let actions = vec![
                action(
                    ctx,
                    "export.movie.mp4",
                    grana_i18n::export::export_movie(language),
                    Role::Filled,
                    ready,
                    Message::Command(Command::ExportMovie { transparent: false }),
                ),
                action(
                    ctx,
                    "export.movie.mov",
                    grana_i18n::export::export_transparent(language),
                    Role::SurfaceHigh,
                    ready,
                    Message::Command(Command::ExportMovie { transparent: true }),
                ),
            ];
            movies.push(buttons(ctx, "export.movie.actions", actions));
        }
    }
    let movies = card(
        ctx,
        "export.movie",
        Icon::Film,
        grana_i18n::export::movie(language),
        Some(&movie_detail),
        movies,
    );
    let sequence = action(
        ctx,
        "export.sequence.all",
        grana_i18n::export::export_sequence(language),
        Role::Filled,
        open && state.io.frames > 0,
        Message::Command(Command::ExportSequence),
    );
    let sequence = card(
        ctx,
        "export.sequence",
        Icon::Layers,
        grana_i18n::export::sequence(language),
        None,
        vec![sequence],
    );
    let dataset = action(
        ctx,
        "export.dataset.all",
        grana_i18n::export::archive(language),
        Role::SurfaceHigh,
        idle && state.access.author(),
        Message::Command(Command::ExportDataset),
    );
    let dataset = card(
        ctx,
        "export.dataset",
        Icon::Cube,
        grana_i18n::export::dataset(language),
        None,
        vec![dataset],
    );
    vec![stills, movies, sequence, dataset]
}

fn objects_tab<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let sets = state.scene.objects.iter().collect::<Vec<&ObjectSet>>();
    let Some(set) = selected_set(state, &sets) else {
        return vec![ctx.empty_state(Icon::Cube, grana_i18n::export::no_objects(language))];
    };
    let id = set.id();
    let ids = sets.iter().map(|set| set.id()).collect::<Vec<_>>();
    let names = sets
        .iter()
        .map(|set| set.name().to_string())
        .collect::<Vec<_>>();
    let selected = sets.iter().position(|held| held.id() == id).unwrap_or(0);
    let detail = format!("{} · {}", set.name(), set.detected());
    let picker = combo(
        ctx,
        "export.set.picker",
        CONTROL_WIDTH,
        selected,
        &names,
        move |index| match ids.get(index) {
            Some(id) => Message::SetExportSet(*id),
            None => Message::Noop,
        },
    );
    let picker = grana_ui::row()
        .width(Length::Fill)
        .align(Align::Start)
        .children([picker]);
    let set_card = card(
        ctx,
        "export.set",
        Icon::Filter,
        grana_i18n::export::object_set(language),
        Some(&detail),
        vec![picker],
    );
    let surfaces = set.kind() != ObjectKind::Spots && set.detected() > 0;
    let every = state.workspace.export_panel.mesh_every;
    let exportable = sets
        .iter()
        .any(|set| set.kind() != ObjectKind::Spots && set.detected() > 0);
    let scope = match every {
        true => MeshScope::Every,
        false => MeshScope::Selected(id),
    };
    let running = state.io.mesh.is_some();
    let options = [
        grana_i18n::export::selected(language),
        grana_i18n::export::all(language),
    ];
    let selector = crate::view::segmented(
        ctx,
        "export.mesh.scope",
        &options,
        usize::from(every),
        move |index| Message::SetExportMeshEvery(index == 1),
    );
    let writes = formats(
        ctx,
        scope,
        open && !running
            && match every {
                true => exportable,
                false => surfaces,
            },
    );
    let mut rows = vec![selector, writes];
    if let Some(mesh) = state.io.mesh {
        rows.extend(mesh_rows(ctx, state, mesh));
    }
    let mesh = card(
        ctx,
        "export.mesh",
        Icon::Cube,
        grana_i18n::export::mesh(language),
        None,
        rows,
    );
    let authoring = state.access.author();
    let local_zarr = state.scene.dataset.origin() == grana_scene::Origin::Zarr;
    let label_ready = authoring && local_zarr && set.detected() > 0;
    let all_labels_ready = authoring && local_zarr && sets.iter().any(|set| set.detected() > 0);
    let label_actions = vec![
        action(
            ctx,
            "export.labels.set",
            grana_i18n::export::save_labels(language),
            Role::Filled,
            open && label_ready,
            Message::Command(Command::ExportLabels(id)),
        ),
        action(
            ctx,
            "export.labels.all",
            grana_i18n::export::all(language),
            Role::SurfaceHigh,
            open && all_labels_ready,
            Message::Command(Command::ExportAllLabels),
        ),
        action(
            ctx,
            "export.labels.archive",
            grana_i18n::export::label_archive(language),
            Role::SurfaceHigh,
            open && set.detected() > 0,
            Message::Command(Command::ExportLabelArchive(id)),
        ),
    ];
    let label_buttons = buttons(ctx, "export.labels.actions", label_actions);
    let labels = card(
        ctx,
        "export.labels",
        Icon::Grid,
        grana_i18n::export::labels(language),
        None,
        vec![label_buttons],
    );
    let tracks = set.kind().trackable() && set.tracks().is_some();
    let geff = action(
        ctx,
        "export.tracks.geff",
        grana_i18n::export::geff(language),
        Role::Filled,
        open && tracks,
        Message::Command(Command::ExportGeff(id)),
    );
    let ctc = action(
        ctx,
        "export.tracks.ctc",
        grana_i18n::export::ctc(language),
        Role::Filled,
        open && tracks,
        Message::Command(Command::ExportCtc(id)),
    );
    let tracks = card(
        ctx,
        "export.tracks",
        Icon::StepForward,
        grana_i18n::export::tracks(language),
        None,
        vec![geff, ctc],
    );
    let localizations = set.localization().is_some();
    let composable = state.localizations.rendered() >= 2;
    let localization_actions = vec![
        action(
            ctx,
            "export.localizations.csv",
            grana_i18n::export::csv(language),
            Role::Filled,
            open && localizations,
            Message::Command(Command::ExportLocalizations(id)),
        ),
        action(
            ctx,
            "export.localizations.image",
            grana_i18n::export::layer(language),
            Role::SurfaceHigh,
            open && localizations,
            Message::Command(Command::ExportLocalizationImage(id)),
        ),
        action(
            ctx,
            "export.localizations.composite",
            grana_i18n::export::composite(language),
            Role::SurfaceHigh,
            open && composable,
            Message::Command(Command::ExportLocalizationComposite),
        ),
    ];
    let localization_buttons = buttons(ctx, "export.localizations.actions", localization_actions);
    let localizations = card(
        ctx,
        "export.localizations",
        Icon::Target,
        grana_i18n::export::localizations(language),
        None,
        vec![localization_buttons],
    );
    vec![set_card, mesh, labels, tracks, localizations]
}

fn formats<'a>(
    ctx: &mut BuildContext<'_, Message>,
    scope: MeshScope,
    open: bool,
) -> Element<'a, Message> {
    let inner = ctx.theme().metrics.corner_xs();
    let mut children = Vec::with_capacity(MESH_FORMATS.len());
    for (index, format) in MESH_FORMATS.into_iter().enumerate() {
        let button = ctx
            .button_enabled(
                format.label(),
                match index {
                    0 => Role::Filled,
                    _ => Role::SurfaceHigh,
                },
                Length::Fill,
                open,
            )
            .named(&format!("export.mesh.{}", format.extension()))
            .shaped(Corners::group_horizontal(
                index,
                MESH_FORMATS.len(),
                Corners::CAPSULE,
                inner,
                index == 0,
            ));
        children.push(match open {
            true => button.press(Message::Command(Command::ExportMeshes { scope, format })),
            false => button,
        });
    }
    buttons(ctx, "export.mesh.formats", children)
}

fn mesh_rows<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    mesh: MeshView<'a>,
) -> Vec<Element<'a, Message>> {
    let mut rows = Vec::with_capacity(mesh.sets.len());
    for (index, id) in mesh.sets.iter().enumerate() {
        let Some(set) = state.scene.objects.get(*id) else {
            continue;
        };
        let written = index < mesh.done;
        let active = index == mesh.done;
        let theme = *ctx.theme();
        let color = match written || active {
            true => theme.palette.on_surface(),
            false => theme.palette.on_surface_variant(),
        };
        let name = ctx
            .text(set.name(), TextStyle::new(theme.font(Level::Body), color))
            .width(Length::Fill);
        let status = match (written, active) {
            (true, _) => ctx.icon(
                Icon::Check,
                16.0,
                theme.palette.primary(),
                IconStyle::FILLED,
            ),
            (false, true) if mesh.total > 0 => ctx.caption(&grana_i18n::export::exporting_frames(
                ctx.language(),
                mesh.done as u32 + 1,
                mesh.total as u32,
            )),
            (false, _) => ctx.caption(""),
        };
        rows.push(
            grana_ui::row()
                .key(Key::new("export.mesh.row").with(id.raw()))
                .width(Length::Fill)
                .gap(ROW_GAP)
                .align(Align::Center)
                .children([name, status]),
        );
    }
    rows
}

fn tables_tab<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let measured = state.measure.set().is_some() && !state.measuring;
    let measure_actions = vec![
        action(
            ctx,
            "export.measure.csv",
            grana_i18n::export::csv(language),
            Role::Filled,
            open && measured,
            Message::Command(Command::ExportMeasure),
        ),
        action(
            ctx,
            "export.measure.chart",
            grana_i18n::export::chart(language),
            Role::SurfaceHigh,
            open && measured,
            Message::Command(Command::SaveChart),
        ),
    ];
    let measure_buttons = buttons(ctx, "export.measure.actions", measure_actions);
    let mut sections = Vec::new();
    sections.push(card(
        ctx,
        "export.measure",
        Icon::Table,
        grana_i18n::export::measurements(language),
        None,
        vec![measure_buttons],
    ));
    let points = state
        .scene
        .annotations
        .iter()
        .filter(|annotation| annotation.kind().tag() == AnnotationTag::Point)
        .count();
    let points_detail = (points > 0).then(|| points.to_string());
    let points_action = action(
        ctx,
        "export.points.csv",
        grana_i18n::export::csv(language),
        Role::SurfaceHigh,
        open && points > 0,
        Message::Command(Command::ExportPoints),
    );
    sections.push(card(
        ctx,
        "export.points",
        Icon::Target,
        grana_i18n::export::measurement_points(language),
        points_detail.as_deref(),
        vec![points_action],
    ));
    let coloc = action(
        ctx,
        "export.coloc.csv",
        grana_i18n::export::csv(language),
        Role::Filled,
        open && state.scene.coloc.result().is_some(),
        Message::Command(Command::ExportColoc),
    );
    sections.push(card(
        ctx,
        "export.coloc",
        Icon::Target,
        grana_i18n::export::coloc(language),
        None,
        vec![coloc],
    ));
    let relation = state.workspace.relation;
    let relation_detail = relation_name(state, relation);
    let relation_button = action(
        ctx,
        "export.relation.csv",
        grana_i18n::export::csv(language),
        Role::Filled,
        open && relation.is_some(),
        match relation {
            Some((source, target, shift)) => Message::Command(Command::ExportRelation {
                source,
                target,
                shift,
            }),
            None => Message::Noop,
        },
    );
    sections.push(card(
        ctx,
        "export.relation",
        Icon::Grid,
        grana_i18n::export::relation(language),
        relation_detail.as_deref(),
        vec![relation_button],
    ));
    let tracked = state
        .scene
        .objects
        .iter()
        .find(|set| set.tracks().is_some());
    let lineage_detail = tracked.map(|set| set.name().to_string());
    let lineage = action(
        ctx,
        "export.lineage.tree",
        grana_i18n::export::save_figure(language),
        Role::Filled,
        open && tracked.is_some(),
        Message::Command(Command::SaveLineage),
    );
    sections.push(card(
        ctx,
        "export.lineage",
        Icon::Columns,
        grana_i18n::export::lineage(language),
        lineage_detail.as_deref(),
        vec![lineage],
    ));
    let provenance = action(
        ctx,
        "export.provenance.crate",
        grana_i18n::export::ro_crate(language),
        Role::SurfaceHigh,
        open,
        Message::Command(Command::ExportProvenance),
    );
    sections.push(card(
        ctx,
        "export.provenance",
        Icon::Info,
        grana_i18n::export::provenance(language),
        None,
        vec![provenance],
    ));
    if state
        .batch
        .is_some_and(|batch| !batch.comparison.is_empty())
    {
        let comparison = action(
            ctx,
            "export.comparison.chart",
            grana_i18n::export::save_figure(language),
            Role::Filled,
            open,
            Message::Command(Command::SaveComparison),
        );
        sections.push(card(
            ctx,
            "export.comparison",
            Icon::Chart,
            grana_i18n::export::comparison(language),
            None,
            vec![comparison],
        ));
    }
    if state.plate.is_some() {
        let plate = action(
            ctx,
            "export.plate.montage",
            grana_i18n::export::png(language),
            Role::Filled,
            open,
            Message::Command(Command::ExportPlate),
        );
        sections.push(card(
            ctx,
            "export.plate",
            Icon::Grid,
            grana_i18n::export::plate(language),
            None,
            vec![plate],
        ));
    }
    sections
}

fn relation_name(
    state: &View<'_>,
    relation: Option<(ObjectSetId, ObjectSetId, i32)>,
) -> Option<String> {
    let (source, target, _) = relation?;
    let objects = &state.scene.objects;
    let source = objects.get(source)?.name().to_string();
    let target = objects.get(target)?.name().to_string();
    Some(format!("{source} → {target}"))
}

fn project_tab<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let authoring = open && state.access.author();
    let actions = vec![
        action(
            ctx,
            "export.share.package",
            grana_i18n::export::share(language),
            Role::Filled,
            authoring,
            Message::Command(Command::ExportPackage),
        ),
        action(
            ctx,
            "export.share.project",
            grana_i18n::export::save_project(language),
            Role::SurfaceHigh,
            authoring,
            Message::Command(Command::SaveProject),
        ),
        action(
            ctx,
            "export.share.project.as",
            grana_i18n::export::save_project_as(language),
            Role::SurfaceHigh,
            authoring,
            Message::Command(Command::SaveProjectAs),
        ),
    ];
    let share_buttons = buttons(ctx, "export.share.actions", actions);
    vec![card(
        ctx,
        "export.share",
        Icon::Folder,
        grana_i18n::export::share(language),
        None,
        vec![share_buttons],
    )]
}

fn selected_set<'a>(state: &View<'a>, sets: &[&'a ObjectSet]) -> Option<&'a ObjectSet> {
    let chosen = state.workspace.export_panel.set;
    chosen
        .and_then(|id| sets.iter().copied().find(|set| set.id() == id))
        .or_else(|| sets.first().copied())
}

fn card<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    symbol: Icon,
    title: &str,
    detail: Option<&str>,
    children: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut rows = vec![
        ctx.card_title(symbol, title, detail)
            .named(&format!("{key}.title")),
    ];
    rows.extend(children);
    ctx.card(Role::Card, Edges::all(14.0), 10.0, rows)
        .named(key)
}

fn form_row<'a>(
    ctx: &mut BuildContext<'_, Message>,
    label: &str,
    content: Element<'a, Message>,
) -> Element<'a, Message> {
    ctx.form_row(LABEL_WIDTH, label, content)
}

fn buttons<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    children: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let gap = ctx.theme().metrics.group_gap();
    grana_ui::row()
        .named(key)
        .width(Length::Fill)
        .gap(gap)
        .align(Align::Center)
        .children(children)
}

fn action<'a>(
    ctx: &mut BuildContext<'_, Message>,
    key: &str,
    label: &str,
    role: Role,
    enabled: bool,
    message: Message,
) -> Element<'a, Message> {
    let button = ctx
        .button_enabled(label, role, Length::Fill, enabled)
        .named(key);
    match enabled {
        true => button.press(message),
        false => button,
    }
}

fn even(value: u32) -> u32 {
    (value.max(2) / 2) * 2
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
    let palette = theme.palette;
    let label = labels.get(selected).cloned().unwrap_or_default();
    let style = TextStyle::new(theme.font(Level::Label), palette.on_surface()).truncating();
    let rest = theme.surface(Role::Field, State::Rest);
    let hover = theme.surface(Role::Field, State::Hover);
    let anchor = grana_ui::canvas(Length::Fixed(width), 30.0)
        .view(label, move |label: &String, painter, info| {
            let surface = if info.hover > 0.5 { hover } else { rest };
            painter.outlined(info.rect, surface.corners, surface.fill, surface.border);
            painter.text_in(
                Rect::from_min_max(
                    info.rect.min + Vec2::new(10.0, 0.0),
                    Vec2::new(info.rect.max.x - 22.0, info.rect.max.y),
                ),
                label,
                style,
                Align::Center,
            );
            icon::chevron(
                painter,
                Vec2::new(info.rect.max.x - 12.0, info.rect.center().y),
                16.0,
                std::f32::consts::FRAC_PI_2,
                palette.on_surface_variant(),
                IconStyle::REGULAR,
            );
        })
        .named(key)
        .press(Message::Noop)
        .cursor(Cursor::Pointing);
    let mut rows = Vec::with_capacity(labels.len());
    for (index, label) in labels.iter().enumerate() {
        rows.push(
            grana_ui::widget::menu_row(&theme, label, index == selected)
                .key(Key::index(key, index))
                .press(message(index)),
        );
    }
    let popup = grana_ui::popover::popup(Key::new(key), width.max(160.0), rows);
    grana_ui::column()
        .width(Length::Auto)
        .children([anchor, popup])
}
