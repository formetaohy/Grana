use grana_event::{Control as Input, Event, Stage, Stream};

use crate::command::SynthesizeArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: SynthesizeArgs) -> Result<String, Error> {
    let events = arguments.execution.events;
    let control = arguments.execution.control;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start("synthesize", arguments.spec.display());
    match execute(arguments, &mut stream, &mut input) {
        Ok(text) => {
            stream.done(false);
            stream.line(text);
            Ok(stream.finish())
        }
        Err(error) => {
            input.poll_cancel(&mut stream);
            if input.cancelled() {
                stream.done(true);
            } else {
                stream.failed(&error);
            }
            let detail = error.to_string();
            let streaming = stream.streaming();
            let output = stream.finish();
            Err(error.streamed(detail, output, streaming))
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn execute(
    arguments: SynthesizeArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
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
    grana_synth::check_file(&arguments.spec).map_err(|error| {
        Error::hinted(
            format!("failed to validate synthetic volume: {error}"),
            "fix the synthesis spec; test with grana synthesize <spec> <output> --dry-run",
        )
        .coded(Code::Input)
    })?;
    grana_plan::validate_target(
        "synthesize",
        &arguments.output,
        grana_plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a new output folder path ending in .zarr or .ozx",
        )
        .coded(Code::Output)
    })?;
    let fingerprint = grana_plan::Fingerprint::new("synthesize")
        .field("spec", hex(&grana_file::sha256_bytes(&spec_bytes)))
        .finish();
    let saved = match arguments.resume {
        true => grana_format::zarr::resume_chunks(&arguments.output, &fingerprint),
        false => 0,
    };
    let state = match grana_plan::State::of("synthesize", &arguments.output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if saved > 0 => grana_plan::State::Resume,
        other => other,
    };
    let mut plan =
        grana_plan::Plan::new("synthesize", &arguments.output, fingerprint.clone(), state)
            .step("prepare", format!("spec {}", arguments.spec.display()))
            .step("write", format!("ome-zarr {}", arguments.output.display()));
    if saved > 0 {
        plan = plan.step("resume", format!("chunks={saved}"));
    }
    stream.emit(crate::plan::event(&plan));
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&plan));
    }
    stream.stage(Stage::Prepare);
    let cancel = input.cancel().clone();
    let mut writing = false;
    let mut progress = |done: usize, total: usize| {
        if !writing {
            writing = true;
            stream.stage(Stage::Write);
        }
        input.poll_cancel(stream);
        stream.progress("write", done, total);
    };
    let outcome = grana_synth::synthesize_file_resumable(
        &arguments.spec,
        &arguments.output,
        &fingerprint,
        arguments.resume,
        &cancel,
        &mut progress,
    );
    drop(progress);
    input.poll_cancel(stream);
    let resumed = outcome.map_err(|error| {
        if cancel.cancelled() {
            Error::failed("cancelled").coded(Code::Cancelled)
        } else {
            Error::hinted(
                format!("failed to write synthetic volume: {error}"),
                "choose a writable output folder ending in .zarr or .ozx",
            )
            .coded(Code::Output)
        }
    })?;
    if cancel.cancelled() {
        return Err(Error::failed("cancelled").coded(Code::Cancelled));
    }
    if resumed > 0 {
        stream.emit(Event::new("resumed").field("count", resumed));
    }
    grana_artifact::record_path_with("synthesize", &arguments.output, Some(&fingerprint)).map_err(
        |error| {
            Error::hinted(
                format!("the synthetic volume was written but {error}"),
                "check the output folder permissions",
            )
            .coded(Code::Output)
        },
    )?;
    grana_log::info!(target: "grana::synth", output = %arguments.output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", arguments.output.display()))
}
