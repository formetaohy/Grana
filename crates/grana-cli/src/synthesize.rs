use std::path::Path;

use crate::Error;

pub(crate) fn run(spec: &Path, output: &Path) -> Result<String, Error> {
    grana_synth::synthesize_file(spec, output).map_err(|error| {
        Error::command(format!("failed to write the synthetic volume: {error}"))
    })?;
    grana_log::info!(target: "grana::synth", output = %output.display(), "a synthetic volume was written");
    Ok(format!("{}\n", output.display()))
}
