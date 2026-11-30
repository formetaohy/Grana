use grana_ui::{BuildContext, Element, Icon, Length, Role};

use super::row;
use crate::message::Message;
use crate::state::Workspace;

pub(super) fn view<'a>(
    ctx: &mut BuildContext<'_, Message>,
    workspace: &Workspace,
    open: bool,
) -> Vec<Element<'a, Message>> {
    let language = ctx.language();
    let language_options = grana_i18n::Language::ALL.map(|candidate| candidate.label());
    let language_selected = grana_i18n::Language::ALL
        .iter()
        .position(|candidate| *candidate == workspace.language)
        .unwrap_or(0);
    let selector = crate::view::segmented(
        ctx,
        "settings.language",
        &language_options,
        language_selected,
        |index| {
            Message::SetLanguage(
                grana_i18n::Language::ALL
                    .get(index)
                    .copied()
                    .unwrap_or(grana_i18n::Language::English),
            )
        },
    )
    .enabled(open);
    let language_row = row::control(
        ctx,
        Icon::Globe,
        grana_i18n::settings::language(language),
        selector,
        open,
    )
    .named("settings.language.row");

    let autosave = row::switch(
        ctx,
        Icon::Save,
        grana_i18n::settings::autosave(language),
        workspace.settings.autosave,
        open,
        Message::SetAutosave,
    )
    .named("settings.autosave");

    let profiling = row::switch(
        ctx,
        Icon::Record,
        grana_i18n::settings::profiling(language),
        workspace.settings.profiling,
        open,
        Message::SetProfiling,
    )
    .named("settings.profiling");

    let timing = row::value_lines(
        ctx,
        Icon::Clock,
        grana_i18n::settings::frame_time(language),
        &timing_detail(workspace, language),
    )
    .named("settings.timing");

    let bricks = row::value_lines(
        ctx,
        Icon::Layers,
        grana_i18n::settings::bricks(language),
        &brick_detail(workspace, language),
    )
    .named("settings.bricks");
    let residency = row::value_lines(
        ctx,
        Icon::Grid,
        grana_i18n::settings::residency(language),
        &residency_detail(workspace, language),
    )
    .named("settings.residency");
    let prefetch = row::value_lines(
        ctx,
        Icon::Record,
        grana_i18n::settings::prefetch(language),
        &prefetch_detail(workspace, language),
    )
    .named("settings.prefetch");
    let shelf = row::value_lines(
        ctx,
        Icon::Cube,
        grana_i18n::settings::shelf(language),
        &shelf_detail(workspace, language),
    )
    .named("settings.shelf");

    let data = workspace.storage.data.as_deref();
    let data_row = row::action(
        ctx,
        Icon::Folder,
        grana_i18n::settings::data(language),
        Some(data.unwrap_or("—")),
        Icon::ChevronRight,
        Message::SettingsAction(crate::state::SettingsRequest::RevealData),
        open && data.is_some(),
    );
    let data_row = match data {
        Some(path) => data_row.tooltip(path),
        None => data_row,
    }
    .named("settings.data");

    let cache = workspace.storage.cache;
    let cache_detail = if workspace.storage.clearing {
        grana_i18n::settings::clearing(language).to_string()
    } else if let Some(freed) = workspace.storage.freed {
        grana_i18n::settings::freed(language, &super::bytes(freed))
    } else {
        cache.map_or_else(|| "—".to_string(), super::bytes)
    };
    let cache_enabled = open
        && !workspace.storage.clearing
        && !workspace.storage.measuring
        && cache.is_some_and(|bytes| bytes > 0);
    let clear = ctx
        .button_width(
            grana_i18n::common::clear(language),
            Role::Outlined,
            Length::Fixed(76.0),
        )
        .named("settings.cache.clear")
        .enabled(cache_enabled)
        .press(Message::SettingsAction(
            crate::state::SettingsRequest::ClearCache,
        ));
    let cache_row = row::button(
        ctx,
        Icon::Layers,
        grana_i18n::settings::cache(language),
        Some(&cache_detail),
        clear,
        cache_enabled,
    )
    .named("settings.cache");

    vec![
        row::section(
            ctx,
            Some(grana_i18n::settings::interface(language)),
            vec![language_row],
        ),
        row::section(
            ctx,
            Some(grana_i18n::settings::graphics(language)),
            vec![profiling, timing],
        ),
        row::section(
            ctx,
            Some(grana_i18n::settings::renderer(language)),
            vec![bricks, residency, prefetch, shelf],
        ),
        row::section(
            ctx,
            Some(grana_i18n::settings::files(language)),
            vec![autosave, data_row, cache_row],
        ),
    ]
}

fn timing_detail(workspace: &Workspace, language: grana_i18n::Language) -> Vec<String> {
    if !workspace.settings.profiling {
        return vec!["—".to_string()];
    }
    let Some(timing) = workspace.timing.as_ref() else {
        return vec![grana_i18n::settings::no_frame(language).to_string()];
    };
    let gpu = timing
        .gpu
        .map_or_else(|| "—".to_string(), |gpu| format!("{:.1}", gpu.total));
    let mut total =
        grana_i18n::settings::frame_total(language, &gpu, &format!("{:.1}", timing.cpu()));
    if let Some(trend) = workspace.profiling.gpu() {
        total.push_str(" · ");
        total.push_str(&grana_i18n::settings::frame_window(
            language,
            &format!("{:.1}", trend.peak),
            &format!("{:.1}", trend.mean),
            trend.window,
        ));
    }
    let mut lines = vec![total];
    if let Some(gpu) = timing.gpu {
        lines.push(grana_i18n::settings::frame_detail(
            language,
            &format!("{:.1}", gpu.prepare),
            &format!("{:.1}", gpu.render),
            gpu.samples,
            &format!("{:.1}", gpu.converge),
            &format!("{:.1}", gpu.present),
        ));
    }
    lines.push(grana_i18n::settings::frame_cpu(
        language,
        &format!("{:.1}", timing.pump),
        &format!("{:.1}", timing.ui),
        &format!("{:.1}", timing.draw),
    ));
    lines
}

fn brick_detail(workspace: &Workspace, language: grana_i18n::Language) -> Vec<String> {
    let Some(statistics) = workspace.statistics else {
        return vec!["—".to_string()];
    };
    vec![
        grana_i18n::settings::brick_line(
            language,
            statistics.uploads,
            statistics.superseded,
            statistics.waits,
        ),
        grana_i18n::settings::brick_bytes(
            language,
            &super::bytes(statistics.payload),
            &super::bytes(statistics.discarded),
        ),
    ]
}

fn residency_detail(workspace: &Workspace, language: grana_i18n::Language) -> Vec<String> {
    let Some(statistics) = workspace.statistics else {
        return vec!["—".to_string()];
    };
    let atlas = workspace
        .profiling
        .latest()
        .map_or(statistics.atlas, |sample| sample.atlas);
    let mut lines = vec![grana_i18n::settings::residency_line(
        language,
        &super::bytes(atlas),
        &super::bytes(statistics.records),
        statistics.times,
    )];
    if let Some(trend) = workspace.profiling.residency() {
        lines.push(grana_i18n::settings::residency_window(
            language,
            trend.last as u64,
            trend.peak as u64,
            trend.mean.round() as u64,
            workspace.profiling.blocked(),
            trend.window,
        ));
    }
    lines
}

fn prefetch_detail(workspace: &Workspace, language: grana_i18n::Language) -> Vec<String> {
    let Some(statistics) = workspace.statistics else {
        return vec!["—".to_string()];
    };
    let mut lines = vec![grana_i18n::settings::prefetch_line(
        language,
        statistics.prefetch_hits,
        statistics.prefetched,
        statistics.evictions,
    )];
    if let Some(trend) = workspace.profiling.prefetch() {
        lines.push(grana_i18n::settings::prefetch_window(
            language,
            trend.last as u64,
            trend.peak as u64,
            &format!("{:.1}", trend.mean),
            trend.window,
        ));
    }
    lines
}

fn shelf_detail(workspace: &Workspace, language: grana_i18n::Language) -> Vec<String> {
    let Some(statistics) = workspace.statistics else {
        return vec!["—".to_string()];
    };
    vec![
        grana_i18n::settings::shelf_line(
            language,
            &super::bytes(statistics.shelf_bytes),
            &super::bytes(statistics.shelf_spilled),
            statistics.shelf_times,
        ),
        grana_i18n::settings::shelf_window(
            language,
            statistics.shelf_hits,
            statistics.shelf_supplied,
            &super::bytes(statistics.shelf_demand),
            &super::bytes(statistics.shelf_share),
        ),
    ]
}
