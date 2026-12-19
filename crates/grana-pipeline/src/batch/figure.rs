use grana_board::{Axis as BoardAxis, Content, LegendItem, PanelKind};
use grana_chart::DistributionStyle;
use grana_i18n::{Fault, Language};
use grana_page::Recorded;
use grana_volume::{ORIENTATION_KEY, Space};
use serde::{Deserialize, Serialize};

use super::pipeline;
use super::{Plan, Row, artifact};

pub(super) const CAPTURE: &str = "figure.toml";

pub(super) const PLOT_CAPTURE: &str = "figure-plot.toml";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Capture {
    pub(super) views: Vec<FigureView>,
    pub(super) legends: Vec<LegendItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) plot: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FigureView {
    pub(super) name: String,
    pub(super) file: String,
    pub(super) world_per_point: f32,
    pub(super) physical: bool,
}

enum Built {
    View(grana_raster::Raster, f32, Space),
    Chart(grana_chart::Page),
    Recorded(Recorded),
    Note,
    Missing(String),
}

pub(super) fn write(
    plan: &Plan,
    rows: &[Option<Row>],
    report: &grana_report::ComparisonReport,
    produced: &mut Vec<&'static str>,
) -> Result<Vec<grana_vector::Page>, Fault> {
    let Some(figure) = plan.protocol.figure() else {
        return Ok(Vec::new());
    };
    if figure.panels.is_empty() {
        return Ok(Vec::new());
    }
    let language = pipeline::language();
    let has_views = figure.view_panels().next().is_some();
    let has_plot = figure
        .panels
        .iter()
        .any(|panel| matches!(panel.kind, PanelKind::Plot));
    let captured_dirs = || {
        plan.datasets
            .iter()
            .enumerate()
            .filter(|(index, dataset)| {
                rows.get(*index)
                    .and_then(Option::as_ref)
                    .is_some_and(|row| row.status.captured())
                    && plan.output.join(dataset.folder()).join(CAPTURE).is_file()
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    let captured_plot = |index: &usize| {
        let folder = plan.output.join(plan.datasets[*index].folder());
        std::fs::read_to_string(folder.join(CAPTURE))
            .ok()
            .and_then(|text| toml::from_str::<Capture>(&text).ok())
            .is_some_and(|capture| capture.plot.is_some())
    };
    let mut candidates = Vec::new();
    if has_views {
        candidates.extend(captured_dirs().into_iter().map(Some));
    } else if has_plot {
        candidates.extend(captured_dirs().into_iter().filter(captured_plot).map(Some));
        if candidates.is_empty() {
            candidates.push(None);
        }
    } else {
        candidates.push(None);
    }
    if candidates.is_empty() {
        candidates.push(None);
    }
    let mut legends = Vec::new();
    let mut captures = Vec::new();
    for index in &candidates {
        let capture = index.and_then(|index| {
            let folder = plan.output.join(plan.datasets[index].folder());
            let text = std::fs::read_to_string(folder.join(CAPTURE)).ok()?;
            toml::from_str::<Capture>(&text).ok()
        });
        if let Some(capture) = &capture {
            grana_board::merge_legends(&mut legends, capture.legends.to_vec());
        }
        captures.push(capture);
    }
    let mut pages = Vec::new();
    let mut orientations = Vec::new();
    for (slot, capture) in candidates.iter().zip(&captures) {
        let folder = slot.map(|index| plan.output.join(plan.datasets[index].folder()));
        if let (Some(folder), Some(capture)) = (&folder, capture) {
            for view in &capture.views {
                if let Ok(Some(orientation)) =
                    grana_raster::text(&folder.join(&view.file), ORIENTATION_KEY)
                    && !orientation.is_empty()
                    && !orientations.contains(&orientation)
                {
                    orientations.push(orientation);
                }
            }
        }
        let plotted = capture.as_ref().and_then(|capture| {
            let folder = folder.as_ref()?;
            let key = capture.plot.as_ref()?;
            let mut pages = Recorded::read(&folder.join(key)).ok()?;
            pages.pop()
        });
        let mut built = Vec::with_capacity(figure.panels.len());
        for panel in &figure.panels {
            let content = match &panel.kind {
                PanelKind::View { view } => {
                    let found = capture
                        .as_ref()
                        .and_then(|capture| capture.views.iter().find(|held| &held.name == view))
                        .and_then(|held| {
                            let folder = folder.as_ref()?;
                            let raster = grana_raster::read(&folder.join(&held.file)).ok()?;
                            let space = if held.physical {
                                Space::Physical
                            } else {
                                Space::Voxel
                            };
                            Some(Built::View(raster, held.world_per_point, space))
                        });
                    found.unwrap_or_else(|| {
                        Built::Missing(grana_i18n::board::missing_view(language).to_string())
                    })
                }
                PanelKind::Plot => match &plotted {
                    Some(recorded) => Built::Recorded(recorded.clone()),
                    None => {
                        Built::Missing(grana_i18n::board::unavailable_chart(language).to_string())
                    }
                },
                PanelKind::Comparison {
                    metric,
                    axis,
                    group,
                    key,
                } => match comparison_page(
                    report,
                    metric.as_deref(),
                    *axis,
                    group.as_deref(),
                    key.as_deref(),
                    language,
                ) {
                    Some(page) => Built::Chart(page),
                    None => Built::Missing(grana_i18n::board::no_comparison(language).to_string()),
                },
                PanelKind::Note { .. } => Built::Note,
            };
            built.push(content);
        }
        let contents = built
            .iter()
            .map(|content| match content {
                Built::View(raster, world_per_point, space) => Content::View {
                    image: raster,
                    world_per_point: *world_per_point,
                    space: *space,
                },
                Built::Chart(page) => Content::Chart(page),
                Built::Recorded(recorded) => Content::Recorded(recorded),
                Built::Note => Content::Note,
                Built::Missing(message) => Content::Unavailable(message.as_str()),
            })
            .collect::<Vec<_>>();
        pages.push(grana_board::page(figure, &contents, &legends, language)?);
    }
    if pages.is_empty() {
        return Ok(pages);
    }
    let metadata = if orientations.is_empty() {
        Vec::new()
    } else {
        vec![(ORIENTATION_KEY.to_string(), orientations.join(" | "))]
    };
    grana_board::write_with_metadata(
        &plan.output.join(artifact::FIGURE_PDF),
        grana_board::Format::Pdf,
        &pages,
        &metadata,
    )?;
    produced.push(artifact::FIGURE_PDF);
    grana_board::write_with_metadata(
        &plan.output.join(artifact::FIGURE_PNG),
        grana_board::Format::Png,
        &pages[..1],
        &metadata,
    )?;
    produced.push(artifact::FIGURE_PNG);
    grana_board::write_with_metadata(
        &plan.output.join(artifact::FIGURE_SVG),
        grana_board::Format::Svg,
        &pages[..1],
        &metadata,
    )?;
    produced.push(artifact::FIGURE_SVG);
    Ok(pages)
}

fn comparison_page(
    report: &grana_report::ComparisonReport,
    metric: Option<&str>,
    axis: BoardAxis,
    group: Option<&str>,
    key: Option<&str>,
    language: Language,
) -> Option<grana_chart::Page> {
    let index = match metric.filter(|name| !name.is_empty()) {
        Some(name) => report
            .metrics
            .iter()
            .position(|metric| metric.key() == name)?,
        None => 0,
    };
    let metric = report.metrics.get(index)?;
    let axis = match axis {
        BoardAxis::Conditions => grana_report::Axis::Conditions,
        BoardAxis::Frames => grana_report::Axis::Frames,
    };
    grana_report::chart(grana_report::Request {
        rows: &report.groups,
        tests: &report.tests,
        interactions: &report.interactions,
        metric,
        index,
        axis,
        group: group.filter(|name| !name.is_empty()),
        key: key.filter(|name| !name.is_empty()),
        style: DistributionStyle::Box,
        language,
    })
    .map(|built| built.page)
}
