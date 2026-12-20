use std::path::Path;

use crate::command::ValidateArgs;
use crate::{Code, Error};

const ZARR_HINT: &str =
    "inspect the named metadata or re-export with grana stitch, synthesize, deconvolve or analyze";
const PROJECT_HINT: &str =
    "re-save with grana project build or grana analyze, or inspect the failing field in the error";
const DIGEST_HINT: &str =
    "re-run the command that wrote the artifact or remove the corrupted output";
const RAW_HINT: &str =
    "target must be a protocol, OME-Zarr/SpatialData store, grana project or raw microscopy file";

pub(crate) fn run(arguments: ValidateArgs) -> Result<String, Error> {
    let target = &arguments.target;
    if grana_project::is_project(target) {
        if arguments.base.is_some() {
            return Err(Error::invalid_hint(
                "--base only compares protocol files",
                "pass a protocol toml with --base",
            ));
        }
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        return validate_project(target);
    }
    if is_zarr(target) {
        if arguments.base.is_some() {
            return Err(Error::invalid_hint(
                "--base only compares protocol files",
                "pass a protocol toml with --base",
            ));
        }
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        return validate_zarr(target);
    }
    if target.exists()
        && let Some(report) = grana_format::validate::check_depth(
            target,
            match arguments.headers_only {
                true => grana_format::validate::Depth::HeadersOnly,
                false => grana_format::validate::Depth::Full,
            },
        )
        .map_err(|error| Error::hinted(error.to_string(), RAW_HINT).coded(Code::Input))?
    {
        return validate_raw(target, report);
    }
    if let Ok(located) = grana_artifact::locate(target) {
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        return validate_artifact(target, located);
    }
    if !target.is_file() {
        return Err(Error::hinted(
            format!(
                "{} is not a protocol, store, project or raw microscopy file",
                target.display()
            ),
            RAW_HINT,
        )
        .coded(Code::Input));
    }
    if arguments.headers_only {
        return Err(headers_only_target());
    }
    let protocol = grana_protocol::Protocol::read(target)?;
    let mut output = format!("{}\n", protocol.digest());
    if let Some(base) = &arguments.base {
        let base = grana_protocol::Protocol::read(base)?;
        let changes = base.changes(&protocol);
        if changes.is_empty() {
            output = format!("identical {}\n", protocol.digest());
        } else {
            output = format!("changes={}\n", changes.len());
            output.push_str(&crate::protocol::change_lines(&changes));
        }
    }
    Ok(output)
}

fn validate_raw(target: &Path, report: grana_format::validate::Report) -> Result<String, Error> {
    let state = if report.ok() { "" } else { "failed " };
    let mut lines = vec![format!("{state}{} {}", report.format(), target.display())];
    if let Some(summary) = report.summary() {
        let spacing = summary.spacing().map_or_else(String::new, |spacing| {
            format!(" spacing={}x{}x{}", spacing[0], spacing[1], spacing[2])
        });
        let names = summary.channel_names();
        let named = names
            .iter()
            .enumerate()
            .any(|(index, name)| name != &format!("channel {index}"));
        let names = match named {
            true => format!(" names={}", names.join(",")),
            false => String::new(),
        };
        lines.push(format!(
            "scenes={} size={}x{}x{}{spacing} channels={} frames={} levels={}{names}",
            summary.scenes(),
            summary.extent()[0],
            summary.extent()[1],
            summary.extent()[2],
            summary.channels(),
            summary.frames(),
            summary.levels()
        ));
    } else if let Some(summary) = image_summary(target) {
        lines.push(summary);
    }
    if let Some(acquisition) = report.acquisition() {
        let expected = acquisition
            .expected_planes
            .map_or_else(|| "?".to_string(), |expected| expected.to_string());
        lines.push(format!(
            "acquisition {} planes={}/{expected} tail={}",
            acquisition.state.as_str(),
            acquisition.complete_planes,
            acquisition.tail_bytes
        ));
    }
    if let Ok(Some(plate)) = grana_image::plate_at(target) {
        lines.push(grana_query::plate_line(&plate));
    }
    lines.push(format!("checks={}", report.checks().len()));
    for check in report.checks() {
        lines.push(format!("check {check}"));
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
            "{} validation failed: {errors} errors, {warnings} warnings at {}",
            report.format(),
            target.display()
        ),
        output,
    )
    .coded(Code::Check)
    .with_hint(report.repair_hint()))
}

fn image_summary(target: &Path) -> Option<String> {
    let source = grana_image::Source::file_series(target.to_path_buf(), 0);
    let image = grana_image::Image::open_stored_with_cache(&source, None).ok()?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let names = pyramid
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    Some(format!(
        "scenes={} size={}x{}x{} spacing={}x{}x{} channels={} frames={} levels={} names={}",
        image.series().len(),
        extent.x(),
        extent.y(),
        extent.z(),
        spacing.x(),
        spacing.y(),
        spacing.z(),
        pyramid.channel_count(),
        pyramid.frame_count(),
        pyramid.level_count(),
        names.join(",")
    ))
}

fn validate_artifact(target: &Path, located: grana_artifact::Located) -> Result<String, Error> {
    let report = located.verify();
    if report.ok() {
        return Ok(format!(
            "{} {}\nfiles={} bytes={}\n",
            report.kind(),
            target.display(),
            report.file_count(),
            report.bytes()
        ));
    }
    let mut output = String::new();
    for check in report.failures() {
        output.push_str(&format!("failed {} {}\n", check.path(), check.state()));
    }
    Err(Error::failed_with(
        format!(
            "artifact verification failed: {} of {} files at {}",
            report.failed_count(),
            report.file_count(),
            target.display()
        ),
        output,
    )
    .coded(Code::Check)
    .with_hint(Some(DIGEST_HINT)))
}

fn headers_only_target() -> Error {
    Error::invalid_hint(
        "--headers-only applies to raw microscopy files",
        "pass --headers-only with a raw microscopy file",
    )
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
    let validation = grana_format::zarr::validate_store(target).map_err(|error| {
        Error::hinted(error.to_string(), zarr_hint(&error.to_string())).coded(Code::Check)
    })?;
    let extent = validation.extent();
    let spacing = validation.spacing();
    let mut output = format!(
        "{} {}\nv={} series={} size={}x{}x{} spacing={}x{}x{} cal={} dt={} channels={} frames={}\n",
        validation.kind().name(),
        target.display(),
        validation.version(),
        validation.series(),
        extent[0],
        extent[1],
        extent[2],
        spacing[0],
        spacing[1],
        spacing[2],
        validation.calibration(),
        validation.frame_interval(),
        validation.channels(),
        validation.frames()
    );
    if validation.orientation().iter().any(Option::is_some) {
        output.push_str(&format!(
            "orientation x={} y={} z={}\n",
            validation.orientation()[0].unwrap_or("-"),
            validation.orientation()[1].unwrap_or("-"),
            validation.orientation()[2].unwrap_or("-")
        ));
    }
    if validation.systems() > 0 || validation.transforms() > 0 {
        let systems = match validation.systems() {
            0 => String::new(),
            count => format!(" systems={count}"),
        };
        output.push_str(&format!(
            "transforms={}{systems}\n",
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
    if let Ok(Some(plate)) = grana_image::plate_at(target) {
        output.push_str(&grana_query::plate_line(&plate));
        output.push('\n');
    }
    output.push_str(match validation.consolidated() {
        true => "consolidated=verified\n",
        false => "consolidated=none\n",
    });
    for notice in validation.notices() {
        output.push_str(&format!("notice {notice}\n"));
    }
    verify_manifest(target)?;
    Ok(output)
}

fn validate_project(target: &Path) -> Result<String, Error> {
    let validation = grana_project::validate(target)
        .map_err(|error| Error::hinted(error.to_string(), PROJECT_HINT).coded(Code::Check))?;
    let extent = validation.extent();
    let spacing = validation.spacing();
    let mut output = format!(
        "project {}\nsize={}x{}x{} spacing={}x{}x{} cal={} dt={}\n",
        target.display(),
        extent[0],
        extent[1],
        extent[2],
        spacing[0],
        spacing[1],
        spacing[2],
        grana_format::zarr::calibration_name(validation.calibration()),
        validation.frame_interval()
    );
    output.push_str(&format!(
        "frames={} sets={} objects={} tracks={} localizations={} views={}\nsource={} fp={}\n",
        validation.frames(),
        validation.sets(),
        validation.objects(),
        validation.tracks(),
        validation.localizations(),
        validation.views(),
        validation.source(),
        validation.fingerprint()
    ));
    verify_manifest(target)?;
    Ok(output)
}

fn verify_manifest(target: &Path) -> Result<(), Error> {
    let located = match grana_artifact::locate(target) {
        Ok(located) => located,
        Err(grana_artifact::Error::MissingManifest { .. }) => return Ok(()),
        Err(error) => return Err(Error::hinted(error.to_string(), DIGEST_HINT).coded(Code::Check)),
    };
    let report = located.verify();
    if report.ok() {
        return Ok(());
    }
    let mut output = String::new();
    for check in report.failures() {
        output.push_str(&format!("failed {} {}\n", check.path(), check.state()));
    }
    Err(Error::failed_with(
        format!(
            "artifact verification failed: {} of {} files at {}",
            report.failed_count(),
            report.file_count(),
            target.display()
        ),
        output,
    )
    .coded(Code::Check)
    .with_hint(Some(DIGEST_HINT)))
}

fn zarr_hint(detail: &str) -> &'static str {
    if detail.contains("legacy") || detail.contains("storage format") {
        "re-export with grana analyze as SpatialData storage format 0.4.1"
    } else if detail.contains("consolidated metadata") {
        "re-export with grana stitch, synthesize, deconvolve or analyze to refresh consolidated metadata"
    } else if detail.contains("SpatialData")
        || detail.contains("spatial")
        || detail.contains("table")
        || detail.contains("shapes")
        || detail.contains("points")
    {
        "fix SpatialData metadata under images, labels, shapes, points or tables, or re-export with grana analyze"
    } else if detail.contains("orientation")
        || detail.contains("unit")
        || detail.contains("spacing")
        || detail.contains("calibration")
        || detail.contains("axis")
        || detail.contains("scale")
        || detail.contains("transform")
        || detail.contains("coordinate system")
    {
        "fix units, orientation, spacing or coordinateTransformations in zarr.json"
    } else {
        ZARR_HINT
    }
}
