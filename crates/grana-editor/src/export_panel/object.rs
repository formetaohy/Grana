use grana_scene::{ObjectKind, ObjectSet, Origin};
use grana_session::{Command, MeshFormat, MeshScope, MeshView};
use grana_ui::{
    Align, BuildContext, Element, Icon, IconStyle, Key, Length, Level, Role, TextStyle,
};

use crate::message::Message;
use crate::state::View;

const MESH_FORMATS: [MeshFormat; 3] = [MeshFormat::Obj, MeshFormat::Stl, MeshFormat::Glb];

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Element<'a, Message> {
    let language = ctx.language();
    let sets = state.scene.objects.iter().collect::<Vec<&ObjectSet>>();
    let Some(selected) = selected_set(state, &sets) else {
        return super::pane(
            "export.scroll.objects",
            None,
            vec![ctx.empty_state(Icon::Cube, grana_i18n::export::no_objects(language))],
        );
    };
    let id = selected.id();
    let ids = sets.iter().map(|set| set.id()).collect::<Vec<_>>();
    let names = sets
        .iter()
        .map(|set| set.name().to_string())
        .collect::<Vec<_>>();
    let index = sets.iter().position(|set| set.id() == id).unwrap_or(0);
    let picker = super::combo(ctx, "export.set", index, &names, move |index| {
        match ids.get(index) {
            Some(id) => Message::SetExportSet(*id),
            None => Message::Noop,
        }
    });
    let selector = super::form_row(ctx, grana_i18n::export::object_set(language), picker);
    let sections = sections(ctx, state, open, selected, &sets);
    super::pane("export.scroll.objects", Some(selector), sections)
}

fn sections<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
    set: &'a ObjectSet,
    sets: &[&'a ObjectSet],
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let id = set.id();
    let detected = set.detected();
    let any_detected = sets.iter().any(|set| set.detected() > 0);
    let summary = format!(
        "{} · {}",
        kind_name(language, set.kind()),
        grana_i18n::export::frame_count(language, detected as u32)
    );
    let every = state.workspace.export_panel.mesh_every;
    let running = state.io.mesh.is_some();
    let ready = open
        && !running
        && match every {
            true => any_detected,
            false => detected > 0,
        };
    let scope = match every {
        true => MeshScope::Every,
        false => MeshScope::Selected(id),
    };
    let scope_labels = [
        grana_i18n::export::selected(language),
        grana_i18n::export::all_sets(language),
    ];
    let scope_control = crate::view::segmented_fill(
        ctx,
        "export.mesh.scope",
        &scope_labels,
        usize::from(every),
        move |index| Message::SetExportMeshEvery(index == 1),
    );
    let mut formats = Vec::with_capacity(MESH_FORMATS.len());
    for format in MESH_FORMATS {
        let key = format!("export.mesh.{}", format.extension());
        let label = format.extension().to_ascii_uppercase();
        let button = super::action(
            ctx,
            &key,
            &label,
            Role::Tonal,
            ready,
            Message::Command(Command::ExportMeshes { scope, format }),
        );
        formats.push(button.tooltip(format.label()));
    }
    let mut mesh_rows = vec![
        scope_control,
        super::action_group(ctx, "export.mesh.formats", formats),
    ];
    if let Some(mesh) = state.io.mesh {
        mesh_rows.extend(mesh_rows_view(ctx, state, mesh));
    }
    let mut cards = vec![super::card(
        ctx,
        "export.mesh",
        Icon::Cube,
        grana_i18n::export::model(language),
        Some(&summary),
        mesh_rows,
    )];
    if detected > 0 {
        let authoring = state.access.author();
        let local_zarr = state.scene.dataset.origin() == Origin::Zarr;
        let label_actions = vec![
            super::action(
                ctx,
                "export.labels.set",
                grana_i18n::export::save_labels(language),
                Role::Tonal,
                open && authoring && local_zarr,
                Message::Command(Command::ExportLabels(id)),
            ),
            super::action(
                ctx,
                "export.labels.all",
                grana_i18n::export::save_all_labels(language),
                Role::Tonal,
                open && authoring && local_zarr && any_detected,
                Message::Command(Command::ExportAllLabels),
            ),
            super::action(
                ctx,
                "export.labels.archive",
                grana_i18n::export::label_archive(language),
                Role::Tonal,
                open,
                Message::Command(Command::ExportLabelArchive(id)),
            ),
        ];
        cards.push(super::card(
            ctx,
            "export.labels",
            Icon::Grid,
            grana_i18n::export::labels(language),
            None,
            vec![super::action_group(
                ctx,
                "export.labels.actions",
                label_actions,
            )],
        ));
    }
    if let Some(tracks) = set.tracks() {
        let detail = grana_i18n::export::track_count(language, tracks.set().len());
        let track_actions = vec![
            super::action(
                ctx,
                "export.tracks.geff",
                grana_i18n::export::geff(language),
                Role::Tonal,
                open,
                Message::Command(Command::ExportGeff(id)),
            ),
            super::action(
                ctx,
                "export.tracks.trackmate",
                grana_i18n::export::trackmate(language),
                Role::Tonal,
                open && grana_scene::TrackExport::TrackMate.supports(set.kind()),
                Message::Command(Command::ExportTrackMate(id)),
            ),
            super::action(
                ctx,
                "export.tracks.ctc",
                grana_i18n::export::ctc(language),
                Role::Tonal,
                open,
                Message::Command(Command::ExportCtc(id)),
            ),
        ];
        cards.push(super::card(
            ctx,
            "export.tracks",
            Icon::StepForward,
            grana_i18n::export::tracks(language),
            Some(&detail),
            vec![super::action_group(
                ctx,
                "export.tracks.actions",
                track_actions,
            )],
        ));
    }
    let composable = state.localizations.rendered() >= 2;
    let localizing = set.kind() == ObjectKind::Spots && detected > 0;
    let source = set.localization().is_some();
    if localizing || composable {
        let localization_actions = vec![
            super::action(
                ctx,
                "export.localizations.file",
                grana_i18n::export::hdf5(language),
                Role::Tonal,
                open && localizing,
                Message::Command(Command::ExportLocalizations(id)),
            ),
            super::action(
                ctx,
                "export.localizations.image",
                grana_i18n::export::layer(language),
                Role::Tonal,
                open && state.access.author() && source,
                Message::Command(Command::ExportLocalizationImage(id)),
            ),
            super::action(
                ctx,
                "export.localizations.composite",
                grana_i18n::export::composite(language),
                Role::Tonal,
                open && composable,
                Message::Command(Command::ExportLocalizationComposite),
            ),
        ];
        cards.push(super::card(
            ctx,
            "export.localizations",
            Icon::Target,
            grana_i18n::export::localizations(language),
            None,
            vec![super::action_group(
                ctx,
                "export.localizations.actions",
                localization_actions,
            )],
        ));
    }
    cards
}

fn mesh_rows_view<'a>(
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
                .gap(8.0)
                .align(Align::Center)
                .children([name, status]),
        );
    }
    rows
}

fn selected_set<'a>(state: &View<'a>, sets: &[&'a ObjectSet]) -> Option<&'a ObjectSet> {
    let chosen = state.workspace.export_panel.set;
    chosen
        .and_then(|id| sets.iter().copied().find(|set| set.id() == id))
        .or_else(|| sets.first().copied())
}

fn kind_name(language: grana_i18n::Language, kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Spots => grana_i18n::object::spots(language),
        ObjectKind::Surfaces => grana_i18n::object::surfaces(language),
        ObjectKind::Filaments => grana_i18n::object::filaments(language),
        ObjectKind::Cells => grana_i18n::object::cells(language),
        ObjectKind::Spines => grana_i18n::object::spines(language),
    }
}
