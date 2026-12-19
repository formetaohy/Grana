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

fn execute(
    arguments: SynthesizeArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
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
    grana_artifact::record_path("synthesize", &arguments.output)
        .map_err(|error| Error::failed(format!("the synthetic volume was written but {error}")))?;
    grana_log::info!(target: "grana::synth", output = %arguments.output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", arguments.output.display()))
}
