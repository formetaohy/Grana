use std::fmt::Write as _;

use crate::copy as report;
use grana_chart::DistributionStyle;
use grana_measure::copy as measure;

use super::{chart_html, close, document_open, escape, files, number, steps};
use crate::chart::pages;
use crate::comparison::{Comparison, ComparisonReport};
use crate::interaction::Interaction;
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
    datasets(&mut page, report);
    comparison(&mut page, report)?;
    significance(&mut page, report);
    steps(
        &mut page,
        report.steps,
        report::reproduce_title(),
        &report::batch_reproduce_note(),
    );
    files(&mut page, report.files, report::batch_artifacts_title());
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

fn datasets(page: &mut String, report: &BatchReport<'_>) {
    let _ = writeln!(
        page,
        "<section class=\"card\"><div class=\"head\"><h2>{}</h2><span class=\"chip\">{}</span></div>\n<div class=\"datasets\">",
        escape(report::batch_datasets_title()),
        report.records.len()
    );
    for record in report.records {
        page.push_str("<article class=\"dataset\">\n");
        match record.snapshot {
            Some(png) => {
                let _ = writeln!(
                    page,
                    "<figure><img alt=\"{}\" src=\"data:image/png;base64,{}\"></figure>",
                    escape(&report::batch_snapshot_alt(record.name)),
                    grana_vector::encode_base64(png)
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
    page.push_str("</div></section>\n");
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
