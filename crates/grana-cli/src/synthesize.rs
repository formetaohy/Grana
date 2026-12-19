use serde::Serialize;

use crate::Error;
use crate::command::SynthesizeArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct SynthesizeResult {
    output: String,
}

pub(crate) fn run(arguments: SynthesizeArgs) -> Result<Reply, Error> {
    grana_synth::synthesize_file(&arguments.spec, &arguments.output)
        .map_err(|error| Error::failed(format!("failed to write the synthetic volume: {error}")))?;
    grana_log::info!(target: "grana::synth", output = %arguments.output.display(), "a synthetic volume was written");
    let output = arguments.output.display().to_string();
    let text = format!("{output}\n");
    Reply::new(text, SynthesizeResult { output })
}
