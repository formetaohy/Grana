use grana_chart::{Chart, DistributionStyle, Page};
use grana_i18n::Language;
use grana_session::SessionView;

use crate::state::Workspace;

pub(crate) use grana_chart::measure::category_flags;

pub(crate) use grana_report::{
    Request as ComparisonRequest, chart as comparison_chart, group_names, set_names,
};

pub fn page(
    view: &SessionView<'_>,
    distribution: DistributionStyle,
    language: Language,
) -> Option<Page> {
    plot_page(view, distribution, language).map(|chart| Page::Plot(Box::new(chart)))
}

pub fn distance_profile_page(
    view: &SessionView<'_>,
    set: grana_scene::ObjectSetId,
    language: Language,
) -> Option<Page> {
    crate::distance::page(view.scene?, set, language)
}

pub fn morph_profile_page(
    view: &SessionView<'_>,
    id: grana_scene::MorphProfileId,
    language: Language,
) -> Option<Page> {
    let scene = view.scene?;
    let profile = scene.profiles.get(id)?;
    let name = scene
        .objects
        .get(profile.set())
        .map_or_else(|| "profile".to_string(), |set| set.name().to_string());
    let title = format!("{name} #{}", profile.object().raw());
    let unit = grana_measure::Unit::length(scene.space()).suffix();
    Some(grana_chart::morph::page(
        profile.shape(),
        title,
        unit,
        DistributionStyle::Box,
        language,
    ))
}

pub fn comparison_page(view: &SessionView<'_>, workspace: &Workspace) -> Option<Page> {
    let metrics = view.batch.as_ref().map_or(&[][..], |batch| batch.metrics);
    let rows = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.comparison);
    let tests = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.significance);
    let interactions = view
        .batch
        .as_ref()
        .map_or(&[][..], |batch| batch.interactions);
    let index = workspace
        .comparison_metric
        .as_ref()
        .and_then(|key| metrics.iter().position(|metric| metric.key() == key))
        .unwrap_or(0);
    let metric = metrics.get(index)?;
    comparison_chart(ComparisonRequest {
        rows,
        tests,
        interactions,
        metric,
        index,
        axis: workspace.comparison_axis,
        group: workspace.comparison_group.as_deref(),
        key: workspace.comparison_key.as_deref(),
        style: workspace.distribution_style,
        language: workspace.language,
    })
    .map(|built| built.page)
}

pub fn figure_chart(
    view: &SessionView<'_>,
    workspace: &Workspace,
    kind: &grana_board::PanelKind,
) -> Option<Page> {
    match kind {
        grana_board::PanelKind::Plot => {
            page(view, workspace.distribution_style, workspace.language)
        }
        grana_board::PanelKind::Comparison {
            metric,
            axis,
            group,
            key,
        } => {
            let metrics = view.batch.as_ref().map_or(&[][..], |batch| batch.metrics);
            let rows = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.comparison);
            let tests = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.significance);
            let interactions = view
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.interactions);
            let index = match metric.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => metrics.iter().position(|metric| metric.key() == name)?,
                None => 0,
            };
            let metric = metrics.get(index)?;
            let axis = match axis {
                grana_board::Axis::Conditions => grana_report::Axis::Conditions,
                grana_board::Axis::Frames => grana_report::Axis::Frames,
            };
            comparison_chart(ComparisonRequest {
                rows,
                tests,
                interactions,
                metric,
                index,
                axis,
                group: group.as_deref().filter(|name| !name.is_empty()),
                key: key.as_deref().filter(|name| !name.is_empty()),
                style: workspace.distribution_style,
                language: workspace.language,
            })
            .map(|built| built.page)
        }
        grana_board::PanelKind::View { .. } | grana_board::PanelKind::Note { .. } => None,
    }
}

fn plot_page(
    view: &SessionView<'_>,
    distribution: DistributionStyle,
    language: Language,
) -> Option<Chart> {
    let measure = view.measure;
    let table = measure.table()?;
    let plot = measure.plot()?;
    let target = measure
        .target()
        .and_then(|id| view.scene.and_then(|scene| scene.objects.get(id)))
        .map(|set| set.name().to_string());
    Some(grana_chart::measure::chart(
        plot,
        table,
        measure.filters(),
        target.as_deref(),
        distribution,
        language,
    ))
}
