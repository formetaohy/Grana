use grana_event::{Control as Input, Stage, Stream};

use crate::Error;
use crate::command::SynthesizeArgs;

pub(crate) fn run(arguments: SynthesizeArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start(format!("synthesize {}", arguments.spec.display()));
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
            Err(match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            })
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
                "failed to read the synthesis spec {}: {error}",
                arguments.spec.display()
            ),
            "pass an existing synthesis spec toml file",
        )
    })?;
    grana_synth::check_file(&arguments.spec).map_err(|error| {
        Error::failed(format!("failed to validate the synthetic volume: {error}"))
    })?;
    grana_plan::validate_target(
        "synthesize",
        &arguments.output,
        grana_plan::Shape::Directory,
    )
    .map_err(|error| Error::failed(error.to_string()))?;
    let fingerprint = grana_plan::Fingerprint::new("synthesize")
        .field("spec", hex(&grana_file::sha256_bytes(&spec_bytes)))
        .finish();
    let state = grana_plan::State::of("synthesize", &arguments.output, &fingerprint);
    let plan = grana_plan::Plan::new("synthesize", &arguments.output, fingerprint.clone(), state)
        .step("prepare", format!("read spec {}", arguments.spec.display()))
        .step(
            "write",
            format!("write ome-zarr to {}", arguments.output.display()),
        );
    stream.emit("plan", plan.event());
    if arguments.dry_run {
        return Ok(plan.dry_run());
    }
    if state == grana_plan::State::UpToDate {
        return Ok(plan.up_to_date());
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
    let outcome = grana_synth::synthesize_file_with(
        &arguments.spec,
        &arguments.output,
        &cancel,
        &mut progress,
    );
    drop(progress);
    input.poll_cancel(stream);
    outcome.map_err(|error| {
        if cancel.cancelled() {
            Error::failed("cancelled")
        } else {
            Error::failed(format!("failed to write the synthetic volume: {error}"))
        }
    })?;
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    grana_artifact::record_path_with("synthesize", &arguments.output, Some(&fingerprint))
        .map_err(|error| Error::failed(format!("the synthetic volume was written but {error}")))?;
    grana_log::info!(target: "grana::synth", output = %arguments.output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", arguments.output.display()))
}
