use std::path::Path;
use std::process::ExitCode;

use grana_i18n::console;

pub(crate) fn run(spec: &Path, output: &Path) -> ExitCode {
    let language = crate::cli::language();
    match grana_synth::synthesize_file(spec, output) {
        Ok(()) => {
            grana_log::info!(target: "grana::synth", output = %output.display(), "a synthetic volume was written");
            ExitCode::SUCCESS
        }
        Err(error) => {
            grana_log::error!(target: "grana::synth", %error, "failed to write the synthetic volume");
            eprintln!("{}", console::render_failed(language, &error.to_string()));
            ExitCode::FAILURE
        }
    }
}
