use std::path::Path;

use crate::command::ValidateArgs;
use crate::format::{bytes, noun};
use crate::{Code, Error};

const ZARR_HINT: &str =
    "inspect the named metadata or re-export with grana stitch, synthesize, deconvolve or analyze";
const PROJECT_HINT: &str =
    "re-save with grana project or grana analyze, or inspect the failing field in the error";
const PROTOCOL_HINT: &str = "fix the protocol toml; run grana validate protocol.toml";
const RAW_HINT: &str =
    "target must be a protocol, OME-Zarr/SpatialData store, grana project or raw microscopy file";

pub(crate) fn run(arguments: ValidateArgs) -> Result<String, Error> {
    let target = &arguments.target;
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let group = match arguments.group.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim().trim_matches('/');
            if trimmed.is_empty() {
                return Err(Error::invalid_hint(
                    "--group needs a zarr group path",
                    "pass --group volumes/raw",
                ));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };
    if grana_project::is_project(target) {
        if spacing.is_some() {
            return Err(spacing_target());
        }
        if arguments.time_pages {
            return Err(time_pages_target());
        }
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        if group.is_some() {
            return Err(group_target());
        }
        return validate_project(target);
    }
    if let Some(remote) = target
        .to_str()
        .filter(|value| grana_image::is_remote(value))
    {
        if spacing.is_some() {
            return Err(spacing_target());
        }
        if arguments.time_pages {
            return Err(time_pages_target());
        }
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        return validate_zarr(Some(remote), target, group.as_deref());
    }
    if is_zarr(target) {
        if spacing.is_some() {
            return Err(spacing_target());
        }
        if arguments.time_pages {
            return Err(time_pages_target());
        }
        if arguments.headers_only {
            return Err(headers_only_target());
        }
        return validate_zarr(None, target, group.as_deref());
    }
    if group.is_some() {
        return Err(group_target());
    }
    if target.exists()
        && let Some(report) = grana_format::validate::check_depth(
            target,
            match arguments.headers_only {
                true => grana_format::validate::Depth::HeadersOnly,
                false => grana_format::validate::Depth::Full,
            },
            arguments.time_pages,
        )
        .map_err(|error| Error::hinted(error.to_string(), RAW_HINT).coded(Code::Input))?
    {
        return validate_raw(target, report, spacing);
    }
    if spacing.is_some() {
        return Err(spacing_target());
    }
    if arguments.time_pages {
        return Err(time_pages_target());
    }
    match grana_artifact::locate(target) {
        Ok(located) => {
            if arguments.headers_only {
                return Err(headers_only_target());
            }
            return crate::artifact::report(&located, target);
        }
        Err(grana_artifact::Error::MissingManifest { .. })
        | Err(grana_artifact::Error::MissingTarget { .. }) => {}
        Err(error) => {
            return Err(Error::hinted(error.to_string(), crate::artifact::HINT).coded(Code::Check));
        }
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
    if target
        .extension()
        .and_then(|extension| extension.to_str())
        .is_none_or(|extension| {
            !extension.eq_ignore_ascii_case(grana_protocol::Protocol::EXTENSION)
        })
    {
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
    let protocol = grana_protocol::Protocol::read(target).map_err(|error| {
        failed_report(
            "protocol",
            target,
            &error.to_string(),
            "protocol validation failed",
            PROTOCOL_HINT,
        )
    })?;
    Ok(format!(
        "ok protocol {}\n  digest {}\n",
        target.display(),
        protocol.digest()
    ))
}

fn failed_report(
    kind: &str,
    target: &Path,
    detail: &str,
    summary: &str,
    hint: &'static str,
) -> Error {
    let output = format!("failed {kind} {}\n  error {detail}\n", target.display());
    Error::failed_with(format!("{summary} at {}", target.display()), output)
        .coded(Code::Check)
        .with_hint(Some(hint))
}

fn validate_raw(
    target: &Path,
    report: grana_format::validate::Report,
    spacing: Option<grana_core::Spacing>,
) -> Result<String, Error> {
    let state = match report.ok() {
        true => "ok",
        false => "failed",
    };
    let mut lines = vec![format!("{state} {} {}", report.format(), target.display())];
    let override_spacing = spacing.map(grana_core::Spacing::axes);
    if let Some(summary) = report.summary() {
        lines.push(volume_line(
            summary.extent(),
            override_spacing.or_else(|| summary.spacing()),
            summary.channels(),
            summary.frames(),
            summary.levels(),
        ));
        let names = summary.channel_names();
        let named = names
            .iter()
            .enumerate()
            .any(|(index, name)| name != &format!("channel {index}"));
        let names = match named {
            true => format!(", channels {}", names.join(", ")),
            false => String::new(),
        };
        lines.push(format!("  scenes {}{names}", summary.scenes()));
    } else if let Some(facts) = image_facts(target, spacing) {
        lines.extend(facts);
    }
    if let Some(acquisition) = report.acquisition() {
        let expected = acquisition
            .expected_planes
            .map_or_else(|| "?".to_string(), |expected| expected.to_string());
        lines.push(format!(
            "  acquisition {}: {}/{} planes complete, {} tail",
            acquisition.state.as_str(),
            acquisition.complete_planes,
            expected,
            bytes(acquisition.tail_bytes)
        ));
    }
    if let Ok(Some(plate)) = grana_image::plate_at(target) {
        lines.push(plate_fact(&plate));
    }
    for check in report.checks() {
        lines.push(format!("  check {check}"));
    }
    for finding in report.findings() {
        let offset = finding
            .offset
            .map_or_else(String::new, |offset| format!(" (offset {offset})"));
        lines.push(format!(
            "  {} {} {}{offset}",
            finding.severity.as_str(),
            finding.code,
            finding.message
        ));
    }
    if report.ok() {
        lines.push(format!("  {} passed", noun(report.checks().len(), "check")));
        return Ok(format!("{}\n", lines.join("\n")));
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
    lines.push(format!("  {errors} errors, {warnings} warnings"));
    let output = format!("{}\n", lines.join("\n"));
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

fn volume_line(
    extent: [u32; 3],
    spacing: Option<[f32; 3]>,
    channels: usize,
    frames: u32,
    levels: usize,
) -> String {
    let mut parts = vec![format!("{}x{}x{} voxels", extent[0], extent[1], extent[2])];
    if let Some(spacing) = spacing {
        parts.push(format!(
            "spacing {}x{}x{}",
            spacing[0], spacing[1], spacing[2]
        ));
    }
    parts.push(noun(channels, "channel"));
    parts.push(noun(frames as usize, "frame"));
    parts.push(noun(levels, "level"));
    format!("  volume {}", parts.join(", "))
}

fn image_facts(target: &Path, spacing: Option<grana_core::Spacing>) -> Option<Vec<String>> {
    let source = grana_image::Source::file_series(target.to_path_buf(), 0).with_spacing(spacing);
    let image = grana_image::Image::open_stored_with_cache(&source, None).ok()?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let names = pyramid
        .channels()
        .iter()
        .map(|channel| channel.name().to_string())
        .collect::<Vec<_>>();
    let named = names
        .iter()
        .enumerate()
        .any(|(index, name)| name != &format!("channel {index}"));
    let names = match named {
        true => format!(", channels {}", names.join(", ")),
        false => String::new(),
    };
    let frames = pyramid.frame_count();
    let dt = match frames > 1 {
        true => format!(", dt {}", pyramid.frame_interval()),
        false => String::new(),
    };
    Some(vec![
        format!(
            "  volume {}x{}x{} voxels, spacing {}x{}x{}, {}, {}{dt}, {}",
            extent.x(),
            extent.y(),
            extent.z(),
            spacing.x(),
            spacing.y(),
            spacing.z(),
            noun(pyramid.channel_count(), "channel"),
            noun(frames as usize, "frame"),
            noun(pyramid.level_count(), "level"),
        ),
        format!("  scenes {}{names}", image.series().len()),
    ])
}

fn plate_fact(plate: &grana_image::Plate) -> String {
    let mut parts = vec![
        format!("{} rows x {} columns", plate.rows(), plate.columns()),
        noun(plate.wells().len(), "well"),
        noun(plate.len(), "field"),
    ];
    if plate.planes_expected() > 0 {
        parts.push(noun(plate.planes_expected() as usize, "plane"));
        if plate.planes_absent() > 0 {
            parts.push(format!("{} absent", plate.planes_absent()));
        }
        if plate.planes_missing() > 0 {
            parts.push(format!("{} missing", plate.planes_missing()));
        }
    }
    parts.push(match plate.complete() {
        true => "complete".to_string(),
        false => "incomplete".to_string(),
    });
    format!("  plate {}: {}", plate.name(), parts.join(", "))
}

fn headers_only_target() -> Error {
    Error::invalid_hint(
        "--headers-only applies to raw microscopy files",
        "pass --headers-only with a raw microscopy file",
    )
}

fn spacing_target() -> Error {
    Error::invalid_hint(
        "--spacing applies to raw microscopy files",
        "pass --spacing with a raw microscopy file",
    )
}

fn time_pages_target() -> Error {
    Error::invalid_hint(
        "--time-pages applies to raw microscopy files",
        "pass --time-pages with a numbered TIFF folder",
    )
}

fn group_target() -> Error {
    Error::invalid_hint(
        "--group applies to a zarr store",
        "pass --group with an OME-Zarr or Zarr store",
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
        && ["zarr.json", ".zgroup", ".zattrs", ".zarray", ".zmetadata"]
            .iter()
            .any(|marker| path.join(marker).is_file())
}

fn validate_zarr(
    remote: Option<&str>,
    target: &Path,
    group: Option<&str>,
) -> Result<String, Error> {
    let held = match (remote, group) {
        (Some(url), Some(group)) => grana_format::zarr::validate_remote_group(url, group),
        (Some(url), None) => grana_format::zarr::validate_remote_store(url),
        (None, Some(group)) => grana_format::zarr::validate_store_group(target, group),
        (None, None) => grana_format::zarr::validate_store(target),
    };
    let validation = held.map_err(|error| {
        let detail = error.to_string();
        let hint = zarr_hint(&detail);
        failed_report("store", target, &detail, "store validation failed", hint)
    })?;
    let extent = validation.extent();
    let spacing = validation.spacing();
    let mut output = format!("ok {} {}\n", validation.kind().name(), target.display());
    if let Some(group) = group {
        output.push_str(&format!("  group {group}\n"));
    }
    output.push_str(&format!(
        "  version {}, {} series, {}x{}x{} voxels, spacing {}x{}x{}, {} calibration, dt {}\n",
        validation.version(),
        validation.series(),
        extent[0],
        extent[1],
        extent[2],
        spacing[0],
        spacing[1],
        spacing[2],
        validation.calibration(),
        validation.frame_interval()
    ));
    output.push_str(&format!(
        "  {}, {}, {}\n",
        noun(validation.channels(), "channel"),
        noun(validation.frames() as usize, "frame"),
        noun(validation.levels(), "level")
    ));
    if validation.orientation().iter().any(Option::is_some) {
        output.push_str(&format!(
            "  orientation x={} y={} z={}\n",
            validation.orientation()[0].unwrap_or("-"),
            validation.orientation()[1].unwrap_or("-"),
            validation.orientation()[2].unwrap_or("-")
        ));
    }
    if let Some(scene) = validation.scene() {
        crate::scene::append(&mut output, "  ", scene);
    } else if validation.systems() > 0 || validation.transforms() > 0 {
        let mut parts = Vec::new();
        if validation.transforms() > 0 {
            parts.push(noun(validation.transforms(), "transform"));
        }
        if validation.systems() > 0 {
            parts.push(noun(validation.systems(), "coordinate system"));
        }
        output.push_str(&format!("  {}\n", parts.join(", ")));
    }
    if validation.kind() == grana_format::zarr::ValidationKind::SpatialData {
        output.push_str(&format!(
            "  elements: {} images, {} labels, {} shapes, {} points, {} tables\n",
            validation.images(),
            validation.labels(),
            validation.shapes(),
            validation.points(),
            validation.tables()
        ));
    }
    if let Ok(Some(plate)) = grana_image::plate_at(target) {
        output.push_str(&plate_fact(&plate));
        output.push('\n');
    }
    output.push_str(match validation.consolidated() {
        true => "  consolidated metadata verified\n",
        false => "  consolidated metadata absent\n",
    });
    for notice in validation.notices() {
        output.push_str(&format!("  notice {notice}\n"));
    }
    if remote.is_none() {
        verify_manifest(target)?;
    }
    Ok(output)
}

fn validate_project(target: &Path) -> Result<String, Error> {
    let validation = grana_project::validate(target).map_err(|error| {
        failed_report(
            "project",
            target,
            &error.to_string(),
            "project validation failed",
            PROJECT_HINT,
        )
    })?;
    let extent = validation.extent();
    let spacing = validation.spacing();
    let mut output = format!("ok project {}\n", target.display());
    output.push_str(&format!(
        "  volume {}x{}x{} voxels, spacing {}x{}x{}, {} calibration, dt {}\n",
        extent[0],
        extent[1],
        extent[2],
        spacing[0],
        spacing[1],
        spacing[2],
        grana_format::zarr::calibration_name(validation.calibration()),
        validation.frame_interval()
    ));
    output.push_str(&format!(
        "  {}, {}, {} objects, {}, {}, {}\n",
        noun(validation.frames() as usize, "frame"),
        noun(validation.sets(), "set"),
        validation.objects(),
        noun(validation.tracks(), "track"),
        noun(validation.localizations(), "localization"),
        noun(validation.views(), "view")
    ));
    output.push_str(&format!("  source {}\n", validation.source()));
    output.push_str(&format!("  fingerprint {}\n", validation.fingerprint()));
    verify_manifest(target)?;
    Ok(output)
}

fn verify_manifest(target: &Path) -> Result<(), Error> {
    let located = match grana_artifact::locate(target) {
        Ok(located) => located,
        Err(grana_artifact::Error::MissingManifest { .. }) => return Ok(()),
        Err(error) => {
            return Err(Error::hinted(error.to_string(), crate::artifact::HINT).coded(Code::Check));
        }
    };
    let report = located.verify();
    if report.ok() {
        return Ok(());
    }
    Err(crate::artifact::failure(&report, target))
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
