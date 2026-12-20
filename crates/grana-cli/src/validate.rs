use std::path::Path;

use crate::Error;
use crate::command::ValidateArgs;

const ZARR_HINT: &str = "inspect the metadata named in the error or re-export the store with grana stitch, synthesize, deconvolve or analyze";
const PROJECT_HINT: &str = "re-save the project with grana project build or grana analyze, or inspect the failing field in the error";
const DIGEST_HINT: &str =
    "re-run the command that wrote the artifact or remove the corrupted output";
const RAW_HINT: &str = "check the input path; validate covers protocols, OME-Zarr and SpatialData stores, grana projects and raw microscopy formats";

pub(crate) fn run(arguments: ValidateArgs) -> Result<String, Error> {
    let target = &arguments.target;
    if grana_project::is_project(target) {
        if arguments.base.is_some() {
            return Err(Error::invalid_hint(
                "--base only compares protocol files",
                "pass a protocol toml with --base or validate an artifact without --base",
            ));
        }
        return validate_project(target);
    }
    if is_zarr(target) {
        if arguments.base.is_some() {
            return Err(Error::invalid_hint(
                "--base only compares protocol files",
                "pass a protocol toml with --base or validate an artifact without --base",
            ));
        }
        return validate_zarr(target);
    }
    if target.exists()
        && let Some(report) = grana_format::validate::check(target)
            .map_err(|error| Error::hinted(error.to_string(), RAW_HINT))?
    {
        return validate_raw(target, report);
    }
    if !target.is_file() {
        return Err(Error::hinted(
            format!(
                "{} is not a protocol, OME-Zarr store, SpatialData store, grana project or raw microscopy file",
                target.display()
            ),
            RAW_HINT,
        ));
    }
    let protocol = grana_protocol::Protocol::read(target)?;
    let mut output = format!("ok {}\n{}\n", protocol.digest(), protocol.summary());
    if let Some(base) = &arguments.base {
        let base = grana_protocol::Protocol::read(base)?;
        let changes = base.changes(&protocol);
        if changes.is_empty() {
            output.push_str("identical\n");
        } else {
            output.push_str(&format!("changes {}\n", changes.len()));
            output.push_str(&crate::protocol::change_lines(&changes));
        }
    }
    Ok(output)
}

fn validate_raw(target: &Path, report: grana_format::validate::Report) -> Result<String, Error> {
    let mut lines = Vec::new();
    lines.push(format!(
        "{} {} {}",
        if report.ok() { "ok" } else { "failed" },
        report.format(),
        target.display()
    ));
    lines.push(format!("format {}", report.name()));
    if let Some(summary) = report.summary() {
        lines.push(format!("scenes {}", summary.scenes()));
        lines.push(format!(
            "extent {}x{}x{}",
            summary.extent()[0],
            summary.extent()[1],
            summary.extent()[2]
        ));
        if let Some(spacing) = summary.spacing() {
            lines.push(format!(
                "spacing {} {} {}",
                spacing[0], spacing[1], spacing[2]
            ));
        }
        lines.push(format!(
            "channels {} frames {}",
            summary.channels(),
            summary.frames()
        ));
        for (index, name) in summary.channel_names().iter().enumerate() {
            lines.push(format!("channel {index} {name}"));
        }
        lines.push(format!("levels {}", summary.levels()));
    } else if let Some(summary) = image_summary(target) {
        lines.push(summary);
    }
    if let Some(acquisition) = report.acquisition() {
        let expected = acquisition
            .expected_planes
            .map_or_else(|| "-".to_string(), |expected| expected.to_string());
        lines.push(format!(
            "acquisition {} complete_planes={} expected_planes={expected} tail_bytes={}",
            acquisition.state.as_str(),
            acquisition.complete_planes,
            acquisition.tail_bytes
        ));
    }
    for finding in report.findings() {
        let offset = finding
            .offset
            .map_or_else(String::new, |offset| format!(" offset={offset}"));
        lines.push(format!(
            "finding {} {} {}{offset}",
            finding.severity.as_str(),
            finding.code,
            finding.message
        ));
    }
    let output = format!("{}\n", lines.join("\n"));
    if report.ok() {
        return Ok(output);
    }
    let errors = report
        .findings()
        .iter()
        .filter(|finding| finding.severity == grana_format::core::Severity::Error)
        .count();
    let warnings = report
        .findings()
        .iter()
        .filter(|finding| finding.severity == grana_format::core::Severity::Warning)
        .count();
    Err(Error::failed_with(
        format!(
            "the {} file at {} failed integrity validation ({errors} error(s), {warnings} warning(s))",
            report.name(),
            target.display()
        ),
        output,
    )
    .with_hint(report.repair_hint()))
}

fn image_summary(target: &Path) -> Option<String> {
    let source = grana_image::Source::file_series(target.to_path_buf(), 0);
    let image = grana_image::Image::open_stored_with_cache(&source, None).ok()?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let mut lines = vec![
        format!("scenes {}", image.series().len()),
        format!("extent {}x{}x{}", extent.x(), extent.y(), extent.z()),
        format!("spacing {} {} {}", spacing.x(), spacing.y(), spacing.z()),
        format!(
            "channels {} frames {}",
            pyramid.channel_count(),
            pyramid.frame_count()
        ),
    ];
    for (index, channel) in pyramid.channels().iter().enumerate() {
        lines.push(format!("channel {index} {}", channel.name()));
    }
    lines.push(format!("levels {}", pyramid.level_count()));
    Some(lines.join("\n"))
}

fn is_zarr(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase);
    if matches!(extension.as_deref(), Some("zarr" | "ozx")) {
        return true;
    }
    path.is_dir()
        && ["zarr.json", ".zgroup", ".zattrs", ".zmetadata"]
            .iter()
            .any(|marker| path.join(marker).is_file())
}

fn validate_zarr(target: &Path) -> Result<String, Error> {
    let validation = grana_format::zarr::validate_store(target)
        .map_err(|error| Error::hinted(error.to_string(), zarr_hint(&error.to_string())))?;
    let mut output = format!("ok {} {}\n", validation.kind().name(), target.display());
    output.push_str(&format!("version {}\n", validation.version()));
    output.push_str(&format!("series {}\n", validation.series()));
    output.push_str(&format!(
        "extent {}x{}x{}\n",
        validation.extent()[0],
        validation.extent()[1],
        validation.extent()[2]
    ));
    output.push_str(&format!(
        "spacing {} {} {}\n",
        validation.spacing()[0],
        validation.spacing()[1],
        validation.spacing()[2]
    ));
    output.push_str(&format!("calibration {}\n", validation.calibration()));
    output.push_str(&format!("interval {}\n", validation.frame_interval()));
    output.push_str(&format!(
        "channels {} frames {}\n",
        validation.channels(),
        validation.frames()
    ));
    output.push_str(&format!(
        "orientation {}\n",
        validation
            .orientation()
            .map(|value| value.unwrap_or("-"))
            .join(" ")
    ));
    if validation.systems() > 0 || validation.transforms() > 0 {
        output.push_str(&format!(
            "transforms systems={} transforms={}\n",
            validation.systems(),
            validation.transforms()
        ));
    }
    if let Some(scene) = validation.scene() {
        for line in scene.lines() {
            output.push_str(&format!("{line}\n"));
        }
    }
    if validation.kind() == grana_format::zarr::ValidationKind::SpatialData {
        output.push_str(&format!(
            "elements images={} labels={} shapes={} points={} tables={}\n",
            validation.images(),
            validation.labels(),
            validation.shapes(),
            validation.points(),
            validation.tables()
        ));
    }
    output.push_str(match validation.consolidated() {
        true => "consolidated verified\n",
        false => "consolidated none\n",
    });
    for notice in validation.notices() {
        output.push_str(&format!("notice {notice}\n"));
    }
    verify_manifest(target)?;
    Ok(output)
}

fn validate_project(target: &Path) -> Result<String, Error> {
    let validation = grana_project::validate(target)
        .map_err(|error| Error::hinted(error.to_string(), PROJECT_HINT))?;
    let mut output = format!("ok project {}\n", target.display());
    output.push_str(&format!(
        "extent {}x{}x{}\n",
        validation.extent()[0],
        validation.extent()[1],
        validation.extent()[2]
    ));
    output.push_str(&format!(
        "spacing {} {} {}\n",
        validation.spacing()[0],
        validation.spacing()[1],
        validation.spacing()[2]
    ));
    output.push_str(&format!(
        "calibration {}\n",
        grana_format::zarr::calibration_name(validation.calibration())
    ));
    output.push_str(&format!("interval {}\n", validation.frame_interval()));
    output.push_str(&format!(
        "frames {} sets {} objects {} tracks {} localizations {} views {}\n",
        validation.frames(),
        validation.sets(),
        validation.objects(),
        validation.tracks(),
        validation.localizations(),
        validation.views()
    ));
    output.push_str(&format!("source {}\n", validation.source()));
    output.push_str(&format!("fingerprint {}\n", validation.fingerprint()));
    verify_manifest(target)?;
    Ok(output)
}

fn verify_manifest(target: &Path) -> Result<(), Error> {
    let located = match grana_artifact::locate(target) {
        Ok(located) => located,
        Err(grana_artifact::Error::MissingManifest { .. }) => return Ok(()),
        Err(error) => return Err(Error::hinted(error.to_string(), DIGEST_HINT)),
    };
    let report = located.verify();
    if report.ok() {
        return Ok(());
    }
    let mut output = String::new();
    for check in report.failures() {
        output.push_str(&format!("failed {} {}\n", check.path(), check.state()));
    }
    output.push_str(&format!(
        "failed {} of {} files\n",
        report.failed_count(),
        report.file_count()
    ));
    Err(Error::failed_with(
        format!(
            "the artifact at {} failed digest verification",
            target.display()
        ),
        output,
    )
    .with_hint(Some(DIGEST_HINT)))
}

fn zarr_hint(detail: &str) -> &'static str {
    if detail.contains("legacy") || detail.contains("storage format") {
        "re-export the store with grana analyze as SpatialData storage format 0.4.1 (container 0.2, Zarr v3)"
    } else if detail.contains("consolidated metadata") {
        "re-run the command that wrote the dataset (stitch, synthesize, deconvolve or analyze) to refresh consolidated metadata"
    } else if detail.contains("SpatialData")
        || detail.contains("spatial")
        || detail.contains("table")
        || detail.contains("shapes")
        || detail.contains("points")
    {
        "fix the SpatialData container metadata under images, labels, shapes, points or tables, or re-export it with grana analyze"
    } else if detail.contains("orientation")
        || detail.contains("unit")
        || detail.contains("spacing")
        || detail.contains("calibration")
        || detail.contains("axis")
        || detail.contains("scale")
        || detail.contains("transform")
        || detail.contains("coordinate system")
    {
        "fix the axis units, orientation, spacing or coordinateTransformations in zarr.json"
    } else {
        ZARR_HINT
    }
}
