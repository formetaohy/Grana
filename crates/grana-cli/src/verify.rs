use std::path::PathBuf;

use crate::command::VerifyArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: VerifyArgs) -> Result<String, Error> {
    let target = PathBuf::from(&arguments.path);
    let located = grana_artifact::locate(&target).map_err(|error| {
        Error::hinted(
            error.to_string(),
            "render, stitch, analyze, deconvolve, synthesize and project write a manifest beside the output",
        )
        .coded(Code::Input)
    })?;
    let report = located.verify();
    if report.ok() {
        let metrics = located
            .manifest()
            .metrics()
            .map(|held| format!("metrics {}\n", held.event()))
            .unwrap_or_default();
        return Ok(format!(
            "{} files={} bytes={}\n{metrics}",
            report.kind(),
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
    .with_hint(Some(
        "re-run the command that wrote the artifact or remove the corrupted output",
    )))
}
