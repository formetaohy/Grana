use std::path::PathBuf;

use crate::Error;
use crate::command::VerifyArgs;

pub(crate) fn run(arguments: VerifyArgs) -> Result<String, Error> {
    let target = PathBuf::from(&arguments.path);
    let located = grana_artifact::locate(&target)
        .map_err(|error| Error::hinted(error.to_string(), "render, stitch, analyze, deconvolve, synthesize, project build and session write an artifact manifest beside their output"))?;
    let report = located.verify();
    if report.ok() {
        let metrics = located
            .manifest()
            .metrics()
            .map(|held| format!("metrics {}\n", held.event()))
            .unwrap_or_default();
        return Ok(format!(
            "ok {} {} files {} bytes\n{metrics}",
            report.kind(),
            report.file_count(),
            report.bytes()
        ));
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
        format!("the artifact at {} failed verification", target.display()),
        output,
    )
    .with_hint(Some(
        "re-run the command that wrote the artifact or remove the corrupted output",
    )))
}
