use std::path::Path;

use grana_i18n::Fault;
use grana_interop::Crate;
use grana_interop::utc_now;

use super::Plan;
use super::Row;
use super::pipeline::artifacts;
use super::resume::{self, Evidence};

const ROOT_PARTS: [(&str, &str); 14] = [
    (
        grana_protocol::Protocol::FILE,
        grana_protocol::Protocol::MEDIA_TYPE,
    ),
    (super::manifest::RUN, "application/toml"),
    (super::artifact::SUMMARY_CSV, "text/csv"),
    (super::artifact::QUALITY_CSV, "text/csv"),
    (super::artifact::COMPARISON_CSV, "text/csv"),
    (super::artifact::FRAMES_CSV, "text/csv"),
    (super::artifact::SIGNIFICANCE_CSV, "text/csv"),
    (super::artifact::TREND_CSV, "text/csv"),
    (super::artifact::SAMPLES_CSV, "text/csv"),
    (super::artifact::SHEET_CSV, "text/csv"),
    (super::artifact::COMPARISON_SVG, "image/svg+xml"),
    (super::artifact::REPORT_PDF, "application/pdf"),
    (super::artifact::SHEET_PNG, "image/png"),
    (super::artifact::SIGNIFICANCE_PNG, "image/png"),
];

struct Fingerprint {
    sha256: String,
    size: u64,
    coverage: String,
}

pub(super) fn write(
    plan: &Plan,
    rows: &[Option<Row>],
    evidence: &[Evidence],
    produced: &[&str],
) -> Result<(), Fault> {
    let name = plan.output.file_name().map_or_else(
        || "grana-batch".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut record = Crate::new(
        &name,
        "A batch analysis of microscopy datasets",
        "Grana",
        env!("CARGO_PKG_VERSION"),
    );
    record.date(&utc_now());
    for (file, media) in ROOT_PARTS {
        let path = plan.output.join(file);
        if !produced.contains(&file) || !path.exists() {
            continue;
        }
        let digest = fingerprint(&path)?;
        record.hashed_part(
            file,
            file,
            media,
            &format!("the batch artifact {file} ({})", digest.coverage),
            Some(digest.size),
            Some(&digest.sha256),
        );
    }
    for (index, dataset) in plan.datasets.iter().enumerate() {
        let input = format!("#input-{}", index + 1);
        let source = match evidence.get(index) {
            Some(evidence)
                if dataset.image_path() == dataset.path()
                    && (evidence.complete || evidence.bytes > 0) =>
            {
                Fingerprint {
                    sha256: evidence.content.hex(),
                    size: evidence.bytes,
                    coverage: coverage(evidence.complete, "the input"),
                }
            }
            _ => fingerprint(dataset.path())?,
        };
        record.input(
            &input,
            &dataset.title(),
            &format!(
                "{} · group {} · fingerprint over {}",
                dataset.label(),
                dataset.group(),
                source.coverage
            ),
            Some(dataset.path()),
            Some(&source.sha256),
            Some(source.size),
        );
        let folder = dataset.folder();
        let relative = folder.display().to_string().replace('\\', "/");
        let output = format!("#output-{}", index + 1);
        let row = rows.get(index).and_then(Option::as_ref);
        record.collection(
            &output,
            &relative,
            &format!(
                "{} objects · {}",
                row.map_or(0, |row| row.objects),
                row.map_or("queued", |row| row.status.name())
            ),
            Some(&plan.output.join(&folder)),
            None,
        );
        let mut results = vec![output.clone()];
        let mut files = artifacts(
            &plan.protocol,
            &dataset.title(),
            plan.project,
            plan.channels,
        );
        files.push(super::RESULT.to_string());
        files.sort();
        files.dedup();
        for file in files {
            let path = plan.output.join(&folder).join(&file);
            if !path.exists() {
                continue;
            }
            let digest = fingerprint(&path)?;
            let id = format!("{relative}/{file}");
            record.hashed_part(
                &id,
                &file,
                media_of(&file),
                &format!("the artifact {file} of {relative} ({})", digest.coverage),
                Some(digest.size),
                Some(&digest.sha256),
            );
            results.push(id);
        }
        record.action_on(
            &format!("#analyse-{}", index + 1),
            &format!("Analyse {}", dataset.title()),
            &format!(
                "{} objects; protocol {:016x}",
                row.map_or(0, |row| row.objects),
                plan.protocol.digest()
            ),
            &input,
            &results,
        );
    }
    record
        .write(&plan.output)
        .map(|_| ())
        .map_err(|error| Fault::external(error.to_string()))
}

fn coverage(complete: bool, subject: &str) -> String {
    if complete {
        format!("every byte of {subject}")
    } else {
        format!("sampled head, middle and tail windows of {subject}")
    }
}

fn fingerprint(path: &Path) -> Result<Fingerprint, Fault> {
    let evidence = resume::sampled(path, &grana_exec::Cancel::new())?.ok_or(Fault::Cancelled)?;
    Ok(Fingerprint {
        sha256: evidence.content.hex(),
        size: evidence.bytes,
        coverage: coverage(evidence.complete, "the file"),
    })
}

fn media_of(file: &str) -> &'static str {
    match file.rsplit('.').next() {
        Some("json") => "application/json",
        Some("toml") => "application/toml",
        Some("csv") => "text/csv",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("tif") | Some("tiff") => "image/tiff",
        Some("mp4") => "video/mp4",
        Some("ome") => "application/octet-stream",
        Some("zarr") | Some("grana") => "application/octet-stream",
        _ => "application/octet-stream",
    }
}
