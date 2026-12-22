use std::fmt::Write as _;

use crate::copy as report;
use grana_chart::DistributionStyle;
use grana_measure::copy as measure;

use super::{chart_html, close, document_open, escape, files, number, steps};
use crate::chart::pages;
use crate::comparison::{Comparison, ComparisonReport};
use crate::interaction::Interaction;
use crate::plate::PlatePanel;
use crate::quality::Metric;
use crate::significance::Significance;

pub struct BatchRecord<'a> {
    pub name: &'a str,
    pub group: &'a str,
    pub scene: &'a str,
    pub status: &'a str,
    pub objects: usize,
    pub detail: &'a str,
    pub calibration: Option<&'a str>,
    pub snapshot: Option<&'a [u8]>,
}

pub struct BatchReport<'a> {
    pub title: &'a str,
    pub facts: &'a [(String, String)],
    pub comparison: &'a ComparisonReport,
    pub figure: Option<&'a str>,
    pub records: &'a [BatchRecord<'a>],
    pub plates: &'a [PlatePanel],
    pub steps: &'a [String],
    pub files: &'a [String],
    pub version: &'a str,
    pub created: &'a str,
}

pub fn html(report: &BatchReport<'_>) -> Result<String, String> {
    let mut page = document_open(report.title, report::batch_tag());
    hero(&mut page, report);
    if let Some(figure) = report.figure {
        figure_section(&mut page, figure);
    }
    for panel in report.plates {
        plate(&mut page, report, panel);
    }
    let mut plain = vec![true; report.records.len()];
    for panel in report.plates {
        for held in &panel.pages {
            for index in &held.records {
                if let Some(slot) = plain.get_mut(*index) {
                    *slot = false;
                }
            }
        }
    }
    let plain = plain
        .iter()
        .enumerate()
        .filter_map(|(index, keep)| keep.then_some(index))
        .collect::<Vec<_>>();
    if !plain.is_empty() || report.plates.is_empty() {
        datasets(&mut page, report, &plain);
    }
    comparison(&mut page, report)?;
    significance(&mut page, report);
    steps(
        &mut page,
        report.steps,
        report::reproduce_title(),
        &report::batch_reproduce_note(),
    );
    files(&mut page, report.files, report::batch_artifacts_title());
    if !report.plates.is_empty() {
        pager_script(&mut page);
    }
    close(
        &mut page,
        &report::batch_footer(report.version, report.created),
    );
    Ok(page)
}

fn hero(page: &mut String, report: &BatchReport<'_>) {
    page.push_str("<section class=\"hero single\">\n<div class=\"lede\">\n");
    let _ = writeln!(
        page,
        "<h1>{}</h1>\n<dl class=\"facts\">",
        escape(report.title)
    );
    for (label, value) in report.facts {
        let _ = writeln!(
            page,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            escape(label),
            escape(value)
        );
    }
    page.push_str("</dl>\n</div>\n</section>\n");
}

fn figure_section(page: &mut String, figure: &str) {
    let _ = writeln!(
        page,
        "<section class=\"card\"><h2>{}</h2>\n<div class=\"chart\">{figure}</div></section>",
        escape(report::batch_figure_title())
    );
}

fn datasets(page: &mut String, report: &BatchReport<'_>, indices: &[usize]) {
    let _ = writeln!(
        page,
        "<section class=\"card\"><div class=\"head\"><h2>{}</h2><span class=\"chip\">{}</span></div>\n<div class=\"datasets\">",
        escape(report::batch_datasets_title()),
        indices.len()
    );
    for index in indices {
        dataset_card(page, &report.records[*index]);
    }
    page.push_str("</div></section>\n");
}

fn dataset_card(page: &mut String, record: &BatchRecord<'_>) {
    page.push_str("<article class=\"dataset\">\n");
    match record.snapshot {
        Some(png) => {
            let _ = writeln!(
                page,
                "<figure><img alt=\"{}\" src=\"data:image/png;base64,{}\"></figure>",
                escape(&report::batch_snapshot_alt(record.name)),
                grana_graphics::vector::encode_base64(png)
            );
        }
        None => {
            let _ = writeln!(
                page,
                "<figure>{}</figure>",
                escape(report::batch_no_snapshot())
            );
        }
    }
    page.push_str("<div class=\"body\">\n");
    let _ = writeln!(
        page,
        "<div class=\"head\"><h3>{}</h3><span class=\"chip\">{}</span></div>",
        escape(record.name),
        escape(record.status)
    );
    let meta = if record.scene.is_empty() {
        record.group.to_string()
    } else {
        format!("{} · {}", record.group, record.scene)
    };
    let _ = writeln!(
        page,
        "<p class=\"meta\">{}</p>\n<dl class=\"facts\">",
        escape(&meta)
    );
    let _ = writeln!(
        page,
        "<div><dt>{}</dt><dd>{}</dd></div>",
        escape(report::batch_objects_name()),
        escape(&report::batch_objects(record.objects))
    );
    if !record.detail.is_empty() {
        let _ = writeln!(
            page,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            escape(report::batch_detail_name()),
            escape(record.detail)
        );
    }
    if let Some(calibration) = record.calibration.filter(|value| !value.is_empty()) {
        let _ = writeln!(
            page,
            "<div><dt>{}</dt><dd>{}</dd></div>",
            escape(report::batch_calibration_name()),
            escape(calibration)
        );
    }
    page.push_str("</dl>\n</div>\n</article>\n");
}

fn plate(page: &mut String, report: &BatchReport<'_>, panel: &PlatePanel) {
    let _ = writeln!(
        page,
        "<section class=\"card plate-panel\" data-pager>\n<div class=\"head\"><h2>{}</h2><span class=\"chip\">{}</span><span class=\"chip\">{} {}</span></div>",
        escape(&panel.title),
        escape(&panel.layout),
        panel.pages.len(),
        escape(report::batch_plate_pages())
    );
    let _ = writeln!(page, "<p class=\"meta\">{}</p>", escape(&panel.subtitle));
    match &panel.overview {
        Some(png) => {
            let _ = writeln!(
                page,
                "<figure class=\"plate-overview\"><img alt=\"{}\" src=\"data:image/png;base64,{}\"></figure>",
                escape(&report::batch_plate_overview_alt(&panel.name)),
                grana_graphics::vector::encode_base64(png)
            );
        }
        None => {
            let _ = writeln!(
                page,
                "<p class=\"note\">{}</p>",
                escape(report::batch_plate_no_overview())
            );
        }
    }
    if !panel.facts.is_empty() {
        page.push_str("<dl class=\"facts\">\n");
        for (label, value) in &panel.facts {
            let _ = writeln!(
                page,
                "<div><dt>{}</dt><dd>{}</dd></div>",
                escape(label),
                escape(value)
            );
        }
        page.push_str("</dl>\n");
    }
    if let Some(table) = &panel.table
        && !table.is_empty()
    {
        let _ = write!(
            page,
            "<details class=\"plate-table\" open><summary>{} · {}</summary>\n<div class=\"scroll\"><table>\n<thead><tr>",
            escape(report::batch_plate_csv_title().as_str()),
            table.rows().len()
        );
        for header in table.headers() {
            let _ = write!(page, "<th>{}</th>", escape(header));
        }
        page.push_str("</tr></thead>\n<tbody>\n");
        for row in table.rows() {
            page.push_str("<tr>");
            for cell in row {
                let _ = write!(page, "<td>{}</td>", escape(cell));
            }
            page.push_str("</tr>\n");
        }
        page.push_str("</tbody></table></div></details>\n");
    }
    if !panel.pages.is_empty() {
        page.push_str("<nav class=\"pager\">");
        let _ = write!(
            page,
            "<button type=\"button\" data-prev>{}</button>",
            escape(report::batch_plate_previous())
        );
        let _ = write!(page, "<span data-position>1 / {}</span>", panel.pages.len());
        page.push_str("<select data-select>");
        for (index, held) in panel.pages.iter().enumerate() {
            let _ = write!(
                page,
                "<option value=\"{index}\">{}</option>",
                escape(&held.label)
            );
        }
        page.push_str("</select>");
        let _ = write!(
            page,
            "<button type=\"button\" data-next>{}</button>",
            escape(report::batch_plate_next())
        );
        page.push_str("</nav>\n<div class=\"plate-pages\">\n");
        for (index, held) in panel.pages.iter().enumerate() {
            let hidden = match index {
                0 => "",
                _ => " hidden",
            };
            let _ = writeln!(
                page,
                "<div class=\"plate-page\" data-page data-page-label=\"{}\"{hidden}>\n<div class=\"head\"><h3>{}</h3><span class=\"chip\">{}</span></div>\n<div class=\"datasets\">",
                escape(&held.label),
                escape(&held.label),
                escape(&held.detail)
            );
            for record in &held.records {
                dataset_card(page, &report.records[*record]);
            }
            page.push_str("</div>\n</div>\n");
        }
        page.push_str("</div>\n");
    }
    page.push_str("</section>\n");
}

fn pager_script(page: &mut String) {
    page.push_str(
        "<script>\ndocument.querySelectorAll('[data-pager]').forEach(function(root){\nvar pages=Array.prototype.slice.call(root.querySelectorAll('[data-page]'));\nif(!pages.length){return;}\nvar select=root.querySelector('[data-select]');\nvar position=root.querySelector('[data-position]');\nvar current=0;\nfunction show(index){current=(index+pages.length)%pages.length;pages.forEach(function(page,slot){page.hidden=slot!==current;});if(select){select.value=String(current);}if(position){position.textContent=(current+1)+' / '+pages.length;}}\nvar previous=root.querySelector('[data-prev]');\nvar next=root.querySelector('[data-next]');\nif(previous){previous.addEventListener('click',function(){show(current-1);});}\nif(next){next.addEventListener('click',function(){show(current+1);});}\nif(select){select.addEventListener('change',function(){show(Number(select.value));});}\nshow(0);\n});\n</script>\n",
    );
}

fn metric_title(metric: &Metric) -> String {
    let translated = measure::column(metric.name());
    let mut characters = translated.chars();
    let name = characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + characters.as_str()
    });
    match metric.unit().suffix() {
        "" => name,
        unit => format!("{name} ({unit})"),
    }
}

fn decimals(metric: &Metric) -> u8 {
    u8::try_from(metric.decimals()).unwrap_or(u8::MAX)
}

fn comparison(page: &mut String, report: &BatchReport<'_>) -> Result<(), String> {
    let comparison = report.comparison;
    let _ = writeln!(
        page,
        "<section class=\"card\"><h2>{}</h2>",
        escape(report::batch_comparison_title())
    );
    if comparison.groups.is_empty() {
        let _ = writeln!(
            page,
            "<p class=\"note\">{}</p></section>",
            escape(&report::batch_no_comparison())
        );
        return Ok(());
    }
    page.push_str("<div class=\"scroll\"><table><thead><tr>");
    let _ = write!(
        page,
        "<th>{}</th><th>{}</th><th>{}</th>",
        escape(report::batch_comparison_name()),
        escape(report::batch_images_name()),
        escape(report::batch_objects_name())
    );
    for metric in &comparison.metrics {
        let _ = write!(page, "<th>{}</th>", escape(&metric_title(metric)));
    }
    page.push_str("</tr></thead>\n<tbody>\n");
    for row in &comparison.groups {
        let title = format!("{} · {}", row.group, row.name);
        let _ = write!(
            page,
            "<tr><td>{}</td><td>{}</td><td>{}</td>",
            escape(&title),
            row.images,
            row.objects
        );
        for (index, metric) in comparison.metrics.iter().enumerate() {
            let _ = write!(
                page,
                "<td>{}</td>",
                summary_cell(row, index, decimals(metric))
            );
        }
        page.push_str("</tr>\n");
    }
    page.push_str("</tbody></table></div>\n");
    let rendered = pages(comparison, DistributionStyle::Box);
    if !rendered.is_empty() {
        page.push_str("<div class=\"charts\">\n");
        for (index, page_data) in rendered.iter().enumerate() {
            page.push_str(&chart_html(page_data, &format!("grana-batch-{index}-"))?);
        }
        page.push_str("</div>\n");
    }
    page.push_str("</section>\n");
    Ok(())
}

fn summary_cell(row: &Comparison, index: usize, decimals: u8) -> String {
    match (row.value(index), row.deviation(index)) {
        (Some(mean), Some(deviation)) => format!(
            "{} ± {}",
            number(mean, decimals),
            number(deviation, decimals)
        ),
        (Some(mean), None) => number(mean, decimals),
        _ => "—".to_string(),
    }
}

fn significance(page: &mut String, report: &BatchReport<'_>) {
    let comparison = report.comparison;
    let _ = writeln!(
        page,
        "<section class=\"card\"><h2>{}</h2>",
        escape(report::batch_significance_title())
    );
    let tests = &comparison.tests;
    if tests.is_empty() {
        let _ = writeln!(
            page,
            "<p class=\"note\">{}</p>",
            escape(&report::batch_no_tests())
        );
    } else {
        let group: Vec<&Significance> = tests.iter().filter(|test| test.frame.is_none()).collect();
        let frame: Vec<&Significance> = tests.iter().filter(|test| test.frame.is_some()).collect();
        let significant = group.iter().filter(|test| test.significant()).count();
        let _ = write!(
            page,
            "<p class=\"note\">{}</p>\n<p class=\"note\">{}</p>\n",
            escape(&report::batch_significant(significant, group.len())),
            escape(&report::batch_test_note())
        );
        if !group.is_empty() {
            test_table(page, &group, false);
        }
        if !frame.is_empty() {
            let _ = writeln!(
                page,
                "<details class=\"tests\"><summary>{} · {}</summary>",
                escape(report::batch_frame_tests_title()),
                frame.len()
            );
            test_table(page, &frame, true);
            page.push_str("</details>\n");
        }
    }
    let interactions = &comparison.interactions;
    if !interactions.is_empty() {
        let _ = writeln!(
            page,
            "<details class=\"tests\"><summary>{} · {}</summary>\n<p class=\"note\">{}</p>",
            escape(report::batch_trend_title()),
            interactions.len(),
            escape(&report::batch_trend_note())
        );
        interaction_table(page, interactions);
        page.push_str("</details>\n");
    }
    page.push_str("</section>\n");
}

fn test_table(page: &mut String, tests: &[&Significance], with_frame: bool) {
    page.push_str("<div class=\"scroll\"><table><thead><tr>");
    if with_frame {
        let _ = write!(page, "<th>{}</th>", escape(report::batch_frame_name()));
    }
    for header in [
        report::batch_comparison_name(),
        report::batch_set_name(),
        report::batch_measurement_name(),
        report::support_label(),
        report::batch_welch_p(),
        report::batch_welch_q(),
        report::batch_rank_p(),
        report::batch_rank_q(),
        report::batch_effect(),
        report::batch_interval(),
        report::batch_mark(),
    ] {
        let _ = write!(page, "<th>{}</th>", escape(header));
    }
    page.push_str("</tr></thead>\n<tbody>\n");
    for test in tests {
        page.push_str("<tr>");
        if let Some(frame) = test.frame.filter(|_| with_frame) {
            let _ = write!(page, "<td>{}</td>", frame + 1);
        }
        let pair = format!("{} vs {}", test.group_a, test.group_b);
        let effect = test
            .effect
            .map_or_else(|| "—".to_string(), |effect| format!("{effect:.2}"));
        let interval = test.interval_text().unwrap_or_else(|| "—".to_string());
        let _ = writeln!(
            page,
            "<td>{}</td><td>{}</td><td>{}</td><td>{} / {} vs {} / {}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(&pair),
            escape(&test.name),
            escape(&metric_title(&test.metric)),
            test.test.samples_a(),
            test.test.clusters_a(),
            test.test.samples_b(),
            test.test.clusters_b(),
            escape(&test.p_text()),
            escape(&test.q_text()),
            escape(&test.rank_p_text()),
            escape(&test.rank_q_text()),
            escape(&effect),
            escape(&interval),
            escape(test.mark())
        );
    }
    page.push_str("</tbody></table></div>\n");
}

fn interaction_table(page: &mut String, tests: &[Interaction]) {
    page.push_str("<div class=\"scroll\"><table><thead><tr>");
    for header in [
        report::batch_comparison_name(),
        report::batch_set_name(),
        report::batch_measurement_name(),
        report::support_label(),
        report::batch_slope_a(),
        report::batch_slope_b(),
        report::batch_welch_p(),
        report::batch_welch_q(),
        report::batch_effect(),
        report::batch_interval(),
        report::batch_mark(),
    ] {
        let _ = write!(page, "<th>{}</th>", escape(header));
    }
    page.push_str("</tr></thead>\n<tbody>\n");
    for test in tests {
        let pair = format!("{} vs {}", test.group_a, test.group_b);
        let decimals = decimals(&test.metric);
        let effect = test
            .effect
            .map_or_else(|| "—".to_string(), |effect| format!("{effect:.2}"));
        let interval = test.interval_text().unwrap_or_else(|| "—".to_string());
        let _ = writeln!(
            page,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{} / {}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            escape(&pair),
            escape(&test.name),
            escape(&metric_title(&test.metric)),
            test.test.n_a(),
            test.test.n_b(),
            number(test.slope_a(), decimals),
            number(test.slope_b(), decimals),
            escape(&test.p_text()),
            escape(&test.q_text()),
            escape(&effect),
            escape(&interval),
            escape(test.mark())
        );
    }
    page.push_str("</tbody></table></div>\n");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comparison::comparison_of;
    use crate::plate::{PlatePage, PlatePanel};

    #[test]
    fn batch_html_pages_plate_records_by_page() {
        let records = [
            BatchRecord {
                name: "C07 field 1",
                group: "Hoechst",
                scene: "",
                status: "ok",
                objects: 12,
                detail: "",
                calibration: None,
                snapshot: None,
            },
            BatchRecord {
                name: "C08 field 1",
                group: "Hoechst",
                scene: "",
                status: "ok",
                objects: 34,
                detail: "",
                calibration: None,
                snapshot: None,
            },
        ];
        let panels = [PlatePanel {
            name: "Hoechst".to_string(),
            title: "Plate Hoechst".to_string(),
            subtitle: "analysis".to_string(),
            layout: "well".to_string(),
            facts: vec![("Selection".to_string(), "all wells".to_string())],
            overview: None,
            table: None,
            pages: vec![
                PlatePage {
                    label: "C07".to_string(),
                    detail: "1 fields".to_string(),
                    records: vec![0],
                },
                PlatePage {
                    label: "C08".to_string(),
                    detail: "1 fields".to_string(),
                    records: vec![1],
                },
            ],
        }];
        let comparison = comparison_of(std::iter::empty::<&crate::quality::Quality>());
        let page = html(&BatchReport {
            title: "Batch report",
            facts: &[],
            comparison: &comparison,
            figure: None,
            records: &records,
            plates: &panels,
            steps: &[],
            files: &[],
            version: "test",
            created: "now",
        })
        .unwrap();
        assert!(page.contains("data-pager"));
        assert!(page.contains("<option value=\"0\">C07</option>"));
        assert!(page.contains("<option value=\"1\">C08</option>"));
        assert!(page.contains("data-page data-page-label=\"C07\">"));
        assert!(page.contains("data-page data-page-label=\"C08\" hidden>"));
        assert!(page.contains("<h3>C07 field 1</h3>"));
        assert!(page.contains("<h3>C08 field 1</h3>"));
        assert!(page.contains("Selection"));
        assert!(!page.contains("Datasets"));
        assert!(page.contains("data-prev"));
        assert!(page.contains("data-next"));
    }
}
