use std::path::PathBuf;
use std::process::ExitCode;

use grana_i18n::console;
use grana_optics::{Psf, PsfParams};

#[derive(clap::Args)]
pub(crate) struct Restore {
    xml: PathBuf,
    output: PathBuf,
    #[arg(long = "na")]
    numerical_aperture: f32,
    #[arg(long)]
    wavelength: f32,
    #[arg(long, default_value_t = 1.33)]
    immersion: f32,
    #[arg(long, default_value_t = 1.33)]
    sample: f32,
    #[arg(long, default_value_t = 0.0)]
    depth: f32,
    #[arg(long, default_value_t = 0)]
    timepoint: u32,
    #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..=1000))]
    iterations: u32,
    #[arg(long, default_value_t = 0.0)]
    tikhonov: f32,
}

pub(crate) fn run(restore: Restore) -> ExitCode {
    let Restore {
        xml,
        output,
        numerical_aperture,
        wavelength,
        immersion,
        sample,
        depth,
        timepoint,
        iterations,
        tikhonov,
    } = restore;
    let params = PsfParams::checked(numerical_aperture, wavelength, immersion, sample, depth);
    let language = crate::cli::language();
    let Some(params) = params else {
        grana_log::error!(target: "grana::deconvolve", "the optical parameters lie outside their physical ranges");
        grana_log::alert!("{}", console::deconvolve_optics(language));
        return ExitCode::FAILURE;
    };
    if !tikhonov.is_finite() || tikhonov < 0.0 {
        grana_log::error!(target: "grana::deconvolve", "the deconvolution settings lie outside their ranges");
        grana_log::alert!("{}", console::deconvolve_settings(language));
        return ExitCode::FAILURE;
    }
    let settings = grana_stitch::Settings::new(iterations, tikhonov);
    let psf = Psf::theoretical(params);
    let dataset = match grana_stitch::load_bdv(&xml, timepoint as usize, &|_| psf.clone()) {
        Ok(dataset) => dataset,
        Err(detail) => {
            grana_log::error!(target: "grana::deconvolve", %detail, "failed to read the BDV dataset");
            grana_log::alert!(
                "{}",
                console::deconvolve_failed(language, &detail.to_string())
            );
            return ExitCode::FAILURE;
        }
    };
    let views = dataset.views().len();
    match grana_stitch::deconvolve_to(
        &dataset,
        &output,
        timepoint,
        0,
        &settings,
        &grana_exec::Cancel::new(),
    ) {
        Ok(summary) => {
            grana_log::info!(
                target: "grana::deconvolve",
                output = %output.display(),
                width = summary.width(),
                height = summary.height(),
                depth = summary.depth(),
                views,
                "the deconvolved volume was written"
            );
            grana_log::out!(
                "{}",
                console::deconvolved(
                    language,
                    summary.width(),
                    summary.height(),
                    summary.depth(),
                    views,
                    summary.levels(),
                    summary.bytes() as f64 / (1024.0 * 1024.0),
                )
            );
            grana_log::out!("{}", output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            grana_log::error!(target: "grana::deconvolve", %error, "the deconvolution failed");
            grana_log::alert!(
                "{}",
                console::deconvolve_failed(language, &error.to_string())
            );
            ExitCode::FAILURE
        }
    }
}
