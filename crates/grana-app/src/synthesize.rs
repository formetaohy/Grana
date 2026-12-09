use std::path::PathBuf;
use std::process::ExitCode;

use grana_i18n::console;

pub fn command(arguments: &[String]) -> Option<ExitCode> {
    let [spec, output] = arguments else {
        return None;
    };
    let language = crate::cli::language();
    match grana_synth::synthesize_file(&PathBuf::from(spec), &PathBuf::from(output)) {
        Ok(()) => {
            grana_log::info!(target: "grana::synth", %output, "a synthetic volume was written");
            Some(ExitCode::SUCCESS)
        }
        Err(error) => {
            grana_log::error!(target: "grana::synth", %error, "failed to write the synthetic volume");
            eprintln!("{}", console::render_failed(language, &error.to_string()));
            Some(ExitCode::FAILURE)
        }
    }
}
