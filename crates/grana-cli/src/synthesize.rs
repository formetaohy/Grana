use crate::Error;
use crate::command::SynthesizeArgs;

pub(crate) fn run(arguments: SynthesizeArgs) -> Result<String, Error> {
    grana_synth::synthesize_file(&arguments.spec, &arguments.output)
        .map_err(|error| Error::failed(format!("failed to write the synthetic volume: {error}")))?;
    grana_log::info!(target: "grana::synth", output = %arguments.output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", arguments.output.display()))
}
