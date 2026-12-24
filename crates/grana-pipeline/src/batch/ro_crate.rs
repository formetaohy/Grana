use std::path::Path;

use grana_base::fault::Fault;
use grana_interop::{Clock, Crate};

use super::Plan;
use super::Row;
use super::resume::{self, Evidence};

const ROOT_PARTS: [(&str, &str); 20] = [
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
    (super::artifact::PLATE_CSV, "text/csv"),
    (super::artifact::COMPARISON_SVG, "image/svg+xml"),
    (super::artifact::REPORT_PDF, "application/pdf"),
    (super::artifact::REPORT_HTML, "text/html"),
    (super::artifact::SHEET_PNG, "image/png"),
    (super::artifact::SIGNIFICANCE_PNG, "image/png"),
    (super::artifact::PLATE_OVERVIEW, "image/png"),
    (super::artifact::FIGURE_PDF, "application/pdf"),
    (super::artifact::FIGURE_PNG, "image/png"),
    (super::artifact::FIGURE_SVG, "image/svg+xml"),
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
    produced: &[String],
    digests: &super::Digests,
    clock: &Clock,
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
    record.date(&clock.now());
    for (file, media) in ROOT_PARTS {
        let path = plan.output.join(file);
        if !produced.iter().any(|item| item == file) || !path.exists() {
            continue;
        }
        let digest = fingerprint(&path, &[])?;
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
            Some(evidence) if dataset.image_path() == dataset.path() && evidence.bytes > 0 => {
                Fingerprint {
                    sha256: evidence.content.hex(),
                    size: evidence.bytes,
                    coverage: coverage("the input"),
                }
            }
            _ => fingerprint(
                dataset.path(),
                &resume::written_labels(&plan.output.join(dataset.folder()), dataset.path()),
            )?,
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
        let folder_path = plan.output.join(&folder);
        if let Some(result_record) = resume::read(&folder_path) {
            for artifact in &result_record.artifacts {
                let file = &artifact.name;
                let path = folder_path.join(file);
                if !path.exists() {
                    continue;
                }
                let id = format!("{relative}/{file}");
                record.hashed_part(
                    &id,
                    file,
                    media_of(file),
                    &format!(
                        "the artifact {file} of {relative} ({})",
                        coverage("the file")
                    ),
                    Some(artifact.bytes),
                    Some(&artifact.content.hex()),
                );
                results.push(id);
            }
            let result = folder_path.join(super::RESULT);
            if result.exists() {
                let digest = fingerprint(&result, &[])?;
                let id = format!("{relative}/{}", super::RESULT);
                record.hashed_part(
                    &id,
                    super::RESULT,
                    media_of(super::RESULT),
                    &format!(
                        "the artifact {} of {relative} ({})",
                        super::RESULT,
                        digest.coverage
                    ),
                    Some(digest.size),
                    Some(&digest.sha256),
                );
                results.push(id);
            }
        }
        record.action_on(
            &format!("#analyse-{}", index + 1),
            &format!("Analyse {}", dataset.title()),
            &format!(
                "{} objects; protocol {}",
                row.map_or(0, |row| row.objects),
                digests.effective[index]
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

fn coverage(subject: &str) -> String {
    format!("every byte of {subject}")
}

fn fingerprint(path: &Path, excluded: &[String]) -> Result<Fingerprint, Fault> {
    let evidence = resume::digested(path, &[], excluded, &grana_base::exec::Cancel::new())?
        .ok_or(Fault::Cancelled)?;
    Ok(Fingerprint {
        sha256: evidence.content.hex(),
        size: evidence.bytes,
        coverage: coverage("the file"),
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
