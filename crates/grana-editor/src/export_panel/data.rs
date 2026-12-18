use grana_scene::AnnotationTag;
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
    let mut sections = Vec::new();
    if let Some(set) = state.measure.set().filter(|_| !state.measuring) {
        let detail = state
            .scene
            .objects
            .get(set)
            .map(|object| object.name().to_string());
        let buttons = vec![
            super::action(
                ctx,
                "export.measure.csv",
                grana_i18n::export::csv(language),
                Role::Filled,
                open,
                Message::Command(Command::ExportMeasure),
            ),
            super::action(
                ctx,
                "export.measure.chart",
                grana_i18n::export::chart(language),
                Role::Tonal,
                open,
                Message::Command(Command::SaveChart),
            ),
        ];
        let actions = super::action_group(ctx, "export.measure.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.measure",
            Icon::Table,
            grana_i18n::export::measurements(language),
            detail.as_deref(),
            vec![actions],
        ));
    }
    let points = state
        .scene
        .annotations
        .iter()
        .filter(|annotation| annotation.kind().tag() == AnnotationTag::Point)
        .count();
    if points > 0 {
        let detail = points.to_string();
        let buttons = vec![super::action(
            ctx,
            "export.points.csv",
            grana_i18n::export::csv(language),
            Role::Tonal,
            open,
            Message::Command(Command::ExportPoints),
        )];
        let actions = super::action_group(ctx, "export.points.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.points",
            Icon::Target,
            grana_i18n::export::measurement_points(language),
            Some(&detail),
            vec![actions],
        ));
    }
    if let Some(result) = state.scene.coloc.result() {
        let pair = result.pair();
        let channels = state.scene.dataset.channels();
        let detail = format!(
            "{} · {}",
            channels[pair.a()].name(),
            channels[pair.b()].name()
        );
        let buttons = vec![super::action(
            ctx,
            "export.coloc.csv",
            grana_i18n::export::csv(language),
            Role::Tonal,
            open,
            Message::Command(Command::ExportColoc),
        )];
        let actions = super::action_group(ctx, "export.coloc.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.coloc",
            Icon::Target,
            grana_i18n::export::coloc(language),
            Some(&detail),
            vec![actions],
        ));
    }
    if let Some(relation) = state.workspace.relation {
        let detail = relation_name(state, relation);
        let (source, target, shift) = relation;
        let buttons = vec![super::action(
            ctx,
            "export.relation.csv",
            grana_i18n::export::csv(language),
            Role::Tonal,
            open,
            Message::Command(Command::ExportRelation {
                source,
                target,
                shift,
            }),
        )];
        let actions = super::action_group(ctx, "export.relation.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.relation",
            Icon::Grid,
            grana_i18n::export::relation(language),
            detail.as_deref(),
            vec![actions],
        ));
    }
    if let Some(set) = tracked_set(state) {
        let detail = set.name().to_string();
        let buttons = vec![super::action(
            ctx,
            "export.lineage.tree",
            grana_i18n::export::save_figure(language),
            Role::Tonal,
            open,
            Message::Command(Command::SaveLineage),
        )];
        let actions = super::action_group(ctx, "export.lineage.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.lineage",
            Icon::Columns,
            grana_i18n::export::lineage(language),
            Some(&detail),
            vec![actions],
        ));
    }
    if state
        .batch
        .is_some_and(|batch| !batch.comparison.is_empty())
    {
        let buttons = vec![super::action(
            ctx,
            "export.comparison.chart",
            grana_i18n::export::chart(language),
            Role::Tonal,
            open,
            Message::Command(Command::SaveComparison),
        )];
        let actions = super::action_group(ctx, "export.comparison.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.comparison",
            Icon::Chart,
            grana_i18n::export::comparison(language),
            None,
            vec![actions],
        ));
    }
    if let Some(plate) = state.plate {
        let detail = plate.plate.name().to_string();
        let buttons = vec![super::action(
            ctx,
            "export.plate.montage",
            grana_i18n::export::png(language),
            Role::Tonal,
            open,
            Message::Command(Command::ExportPlate),
        )];
        let actions = super::action_group(ctx, "export.plate.actions", buttons);
        sections.push(super::card(
            ctx,
            "export.plate",
            Icon::Grid,
            grana_i18n::export::plate(language),
            Some(&detail),
            vec![actions],
        ));
    }
    if sections.is_empty() {
        sections.push(ctx.empty_state(Icon::Table, grana_i18n::export::no_data(language)));
    }
    sections
}

fn tracked_set<'a>(state: &'a View<'a>) -> Option<&'a grana_scene::ObjectSet> {
    state
        .workspace
        .track_set
        .or_else(|| state.scene.selection().map(|selection| selection.set))
        .and_then(|set| state.scene.objects.get(set))
        .filter(|set| set.tracks().is_some())
        .or_else(|| {
            state
                .scene
                .objects
                .iter()
                .find(|set| set.tracks().is_some())
        })
}

fn relation_name(
    state: &View<'_>,
    relation: (grana_scene::ObjectSetId, grana_scene::ObjectSetId, i32),
) -> Option<String> {
    let (source, target, _) = relation;
    let objects = &state.scene.objects;
    let source = objects.get(source)?.name().to_string();
    let target = objects.get(target)?.name().to_string();
    Some(format!("{source} → {target}"))
}
