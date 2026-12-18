use std::collections::BTreeSet;

use grana_i18n::{Fault, batch as wording, report};
use grana_report::{BatchRecord, BatchReport, ComparisonReport};

use super::{Digests, Plan, Row, artifact, pipeline, resume};

pub(super) fn write(
    plan: &Plan,
    rows: &[Option<Row>],
    comparison: &ComparisonReport,
    digests: &Digests,
    figure: Option<&str>,
    produced: &mut Vec<&'static str>,
) -> Result<(), Fault> {
    let language = pipeline::language();
    let snapshot = pipeline::capture_files(&plan.protocol, "snapshot", Some("png"))
        .into_iter()
        .next();
    let mut names = Vec::with_capacity(plan.datasets.len());
    let mut groups = Vec::with_capacity(plan.datasets.len());
    let mut scenes = Vec::with_capacity(plan.datasets.len());
    let mut statuses = Vec::with_capacity(plan.datasets.len());
    let mut details = Vec::with_capacity(plan.datasets.len());
    let mut calibrations = Vec::with_capacity(plan.datasets.len());
    let mut snapshots = Vec::with_capacity(plan.datasets.len());
    let mut objects = Vec::with_capacity(plan.datasets.len());
    let mut captured = 0usize;
    for (index, dataset) in plan.datasets.iter().enumerate() {
        let row = rows.get(index).and_then(Option::as_ref);
        let status = row.map_or("queued", |row| row.status.name());
        if row.is_some_and(|row| row.status.captured()) {
            captured += 1;
        }
        names.push(dataset.title());
        groups.push(dataset.group().to_string());
        scenes.push(dataset.scene_label());
        statuses.push(
            match status {
                "ok" => wording::complete(language),
                "resumed" => wording::resumed(language),
                "failed" => wording::failed(language),
                "cancelled" => wording::cancelled(language),
                _ => wording::queued(language),
            }
            .to_string(),
        );
        details.push(row.map_or_else(String::new, |row| row.detail.clone()));
        calibrations.push(row.and_then(|row| row.calibration.clone()));
        objects.push(row.map_or(0, |row| row.objects));
        snapshots.push(match (snapshot.as_deref(), row) {
            (Some(file), Some(row)) if row.status.captured() => {
                std::fs::read(plan.output.join(dataset.folder()).join(file)).ok()
            }
            _ => None,
        });
    }
    let records = (0..plan.datasets.len())
        .map(|index| BatchRecord {
            name: &names[index],
            group: &groups[index],
            scene: &scenes[index],
            status: &statuses[index],
            objects: objects[index],
            detail: &details[index],
            calibration: calibrations[index].as_deref(),
            snapshot: snapshots[index].as_deref(),
        })
        .collect::<Vec<_>>();
    let group_count = groups
        .iter()
        .filter(|group| !group.is_empty())
        .collect::<BTreeSet<_>>()
        .len();
    let facts = vec![
        (
            report::batch_datasets_title(language).to_string(),
            plan.datasets.len().to_string(),
        ),
        (
            report::batch_groups(language).to_string(),
            group_count.to_string(),
        ),
        (
            report::batch_captured(language).to_string(),
            format!("{captured} / {}", plan.datasets.len()),
        ),
        (report::batch_build(language).to_string(), resume::build()),
        (
            report::batch_protocol_digest(language).to_string(),
            digests.plan.to_string(),
        ),
    ];
    let steps = plan
        .protocol
        .summary()
        .split(" · ")
        .filter(|clause| !clause.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut files = produced
        .iter()
        .map(|file| (*file).to_string())
        .collect::<Vec<_>>();
    files.push(artifact::REPORT_HTML.to_string());
    let title = plan.output.file_name().map_or_else(
        || report::batch_batch_title(language).to_string(),
        |name| {
            format!(
                "{} · {}",
                report::batch_batch_title(language),
                name.to_string_lossy()
            )
        },
    );
    let created = plan.clock.now();
    let page = grana_report::batch_html(&BatchReport {
        title: &title,
        facts: &facts,
        comparison,
        figure,
        records: &records,
        steps: &steps,
        files: &files,
        version: env!("CARGO_PKG_VERSION"),
        created: &created,
        language,
    })
    .map_err(Fault::external)?;
    let path = plan.output.join(artifact::REPORT_HTML);
    grana_file::write(&path, page.as_bytes()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    produced.push(artifact::REPORT_HTML);
    Ok(())
}
