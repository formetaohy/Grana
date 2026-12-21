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
        let mut output = format!(
            "ok {} {}\n  {}, {}\n",
            report.kind(),
            target.display(),
            crate::format::noun(report.file_count(), "file"),
            crate::format::bytes(report.bytes())
        );
        if let Some(metrics) = located.manifest().metrics() {
            output.push_str(&format!(
                "  metrics {:.1} ms, peak memory {}, peak gpu {}, {} cache hits, {} retries, {} evicted\n",
                metrics.elapsed_ms(),
                crate::format::bytes(metrics.peak_memory_bytes()),
                crate::format::bytes(metrics.peak_gpu_bytes()),
                metrics.cache_hits(),
                metrics.retries(),
                crate::format::bytes(metrics.evicted_bytes())
            ));
        }
        return Ok(output);
    }
    let mut output = format!("failed {} {}\n", report.kind(), target.display());
    for check in report.failures() {
        output.push_str(&format!("  {}: {}\n", check.path(), check.state()));
    }
    output.push_str(&format!(
        "  {} of {} files failed\n",
        report.failed_count(),
        report.file_count()
    ));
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
