use crate::command::SynthesizeArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: SynthesizeArgs) -> Result<String, Error> {
    execute(arguments)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn execute(arguments: SynthesizeArgs) -> Result<String, Error> {
    let spec_bytes = std::fs::read(&arguments.spec).map_err(|error| {
        Error::hinted(
            format!(
                "failed to read synthesis spec {}: {error}",
                arguments.spec.display()
            ),
            "pass an existing synthesis spec toml file",
        )
        .coded(Code::Input)
    })?;
    grana_image::synth::check_file(&arguments.spec).map_err(|error| {
        Error::hinted(
            format!("failed to validate synthetic volume: {error}"),
            "fix the synthesis spec; test with grana synthesize <spec> <output> --dry-run",
        )
        .coded(Code::Input)
    })?;
    grana_artifact::plan::validate_target(
        "synthesize",
        &arguments.output,
        grana_artifact::plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a new output folder path ending in .zarr or .ozx",
        )
        .coded(Code::Output)
    })?;
    let fingerprint = grana_artifact::plan::Fingerprint::new("synthesize")
        .field("spec", hex(&grana_file::sha256_bytes(&spec_bytes)))
        .finish();
    let saved = match arguments.resume {
        true => grana_format::zarr::resume_chunks(&arguments.output, &fingerprint),
        false => 0,
    };
    let state = match grana_artifact::plan::State::of("synthesize", &arguments.output, &fingerprint)
    {
        grana_artifact::plan::State::UpToDate => grana_artifact::plan::State::UpToDate,
        _ if saved > 0 => grana_artifact::plan::State::Resume,
        other => other,
    };
    let mut plan = grana_artifact::plan::Plan::new(
        "synthesize",
        &arguments.output,
        fingerprint.clone(),
        state,
    )
    .step("prepare", format!("spec {}", arguments.spec.display()))
    .step("write", format!("ome-zarr {}", arguments.output.display()));
    if saved > 0 {
        plan = plan.step("resume", format!("chunks={saved}"));
    }
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    if state == grana_artifact::plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&plan));
    }
    let cancel = grana_base::sync::Cancel::new();
    let mut progress = crate::progress::Progress::new();
    let mut update = |done: usize, total: usize| {
        progress.update("synthesizing", done, total);
    };
    let outcome = grana_image::synth::synthesize_file_resumable(
        &arguments.spec,
        &arguments.output,
        &fingerprint,
        arguments.resume,
        &cancel,
        &mut update,
    );
    drop(update);
    progress.finish();
    outcome.map_err(|error| {
        Error::hinted(
            format!("failed to write synthetic volume: {error}"),
            "choose a writable output folder ending in .zarr or .ozx",
        )
        .coded(Code::Output)
    })?;
    grana_artifact::record_path_with("synthesize", &arguments.output, Some(&fingerprint)).map_err(
        |error| {
            Error::hinted(
                format!("the synthetic volume was written but {error}"),
                "check the output folder permissions",
            )
            .coded(Code::Output)
        },
    )?;
    grana_base::info!(target: "crate::synth", output = %arguments.output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", arguments.output.display()))
}
