use grana_session::Command;
use grana_ui::{BuildContext, Element, Icon, Role};

use crate::message::Message;
use crate::state::View;

pub(super) fn sections<'a>(
    ctx: &mut BuildContext<'_, Message>,
    state: &'a View<'a>,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let authoring = open && state.access.author();
    let idle = open && state.io.exporting.is_none();
    let project_name = state.io.name.clone();
    let buttons = vec![
        super::action(
            ctx,
            "export.project.save",
            grana_i18n::export::save_project(language),
            Role::Filled,
            authoring,
            Message::Command(Command::SaveProject),
        ),
        super::action(
            ctx,
            "export.project.save_as",
            grana_i18n::export::save_project_as(language),
            Role::Tonal,
            authoring,
            Message::Command(Command::SaveProjectAs),
        ),
    ];
    let project_actions = super::action_group(ctx, "export.project.actions", buttons);
    let project = super::card(
        ctx,
        "export.project",
        Icon::Save,
        grana_i18n::export::project(language),
        project_name.as_deref(),
        vec![project_actions],
    );
    let buttons = vec![
        super::action(
            ctx,
            "export.dataset.archive",
            grana_i18n::export::export_archive(language),
            Role::Tonal,
            idle,
            Message::Command(Command::ExportDataset),
        ),
        super::action(
            ctx,
            "export.dataset.spatialdata",
            grana_i18n::export::spatialdata(language),
            Role::Tonal,
            idle,
            Message::Command(Command::ExportSpatialData),
        ),
    ];
    let dataset_actions = super::action_group(ctx, "export.dataset.actions", buttons);
    let dataset = super::card(
        ctx,
        "export.dataset",
        Icon::Layers,
        grana_i18n::export::dataset(language),
        Some("OME-Zarr / OME-TIFF / SpatialData"),
        vec![dataset_actions],
    );
    let buttons = vec![super::action(
        ctx,
        "export.share.package",
        grana_i18n::export::export_share(language),
        Role::Tonal,
        authoring,
        Message::Command(Command::ExportPackage),
    )];
    let share_actions = super::action_group(ctx, "export.share.actions", buttons);
    let share = super::card(
        ctx,
        "export.share",
        Icon::Globe,
        grana_i18n::export::share(language),
        None,
        vec![share_actions],
    );
    let buttons = vec![super::action(
        ctx,
        "export.provenance.crate",
        grana_i18n::export::ro_crate(language),
        Role::Tonal,
        open,
        Message::Command(Command::ExportProvenance),
    )];
    let provenance_actions = super::action_group(ctx, "export.provenance.actions", buttons);
    let provenance = super::card(
        ctx,
        "export.provenance",
        Icon::Info,
        grana_i18n::export::provenance(language),
        Some("RO-Crate"),
        vec![provenance_actions],
    );
    vec![project, dataset, share, provenance]
}
