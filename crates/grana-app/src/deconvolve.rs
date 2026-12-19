use std::path::PathBuf;
use std::process::ExitCode;

use grana_i18n::console;
use grana_optics::{Psf, PsfParams};

pub fn command(arguments: &[String]) -> Option<ExitCode> {
    let mut paths = Vec::new();
    let mut timepoint = 0usize;
    let mut iterations = 10u32;
    let mut tikhonov = 0.0f32;
    let mut numerical_aperture = None;
    let mut wavelength = None;
    let mut immersion = 1.33f32;
    let mut sample = 1.33f32;
    let mut depth = 0.0f32;
    let mut psf_file: Option<PathBuf> = None;
    let mut index = 0;
    while index < arguments.len() {
        let value = arguments.get(index + 1)?;
        match arguments[index].as_str() {
            "--timepoint" => {
                timepoint = value.parse().ok()?;
                index += 2;
            }
            "--iterations" => {
                iterations = value.parse().ok()?;
                index += 2;
            }
            "--tikhonov" => {
                tikhonov = value.parse().ok()?;
                index += 2;
            }
            "--na" => {
                numerical_aperture = Some(value.parse().ok()?);
                index += 2;
            }
            "--wavelength" => {
                wavelength = Some(value.parse().ok()?);
                index += 2;
            }
            "--immersion" => {
                immersion = value.parse().ok()?;
                index += 2;
            }
            "--sample" => {
                sample = value.parse().ok()?;
                index += 2;
            }
            "--depth" => {
                depth = value.parse().ok()?;
                index += 2;
            }
            "--psf" => {
                psf_file = Some(PathBuf::from(value));
                index += 2;
            }
            option if option.starts_with("--") => return None,
            _ => {
                paths.push(arguments[index].clone());
                index += 1;
            }
        }
    }
    let [xml, output] = paths.as_slice() else {
        return None;
    };
    let language = crate::cli::language();
    let psf = match psf_file {
        Some(path) => {
            if numerical_aperture.is_some() || wavelength.is_some() {
                let detail = "pass either a point spread function file or optical parameters";
                grana_log::error!(target: "grana::deconvolve", "{detail}");
                grana_log::alert!("{}", console::deconvolve_failed(language, detail));
                return Some(ExitCode::FAILURE);
            }
            match Psf::read_file(&path) {
                Ok(psf) => psf,
                Err(detail) => {
                    grana_log::error!(target: "grana::deconvolve", path = %path.display(), %detail, "failed to read the point spread function");
                    grana_log::alert!("{}", console::deconvolve_failed(language, &detail));
                    return Some(ExitCode::FAILURE);
                }
            }
        }
        None => {
            let (numerical_aperture, wavelength) = (numerical_aperture?, wavelength?);
            let Some(params) =
                PsfParams::checked(numerical_aperture, wavelength, immersion, sample, depth)
            else {
                grana_log::error!(target: "grana::deconvolve", "the optical parameters lie outside their physical ranges");
                grana_log::alert!("{}", console::deconvolve_optics(language));
                return Some(ExitCode::FAILURE);
            };
            Psf::theoretical(params)
        }
    };
    if !(1..=1000).contains(&iterations) || !tikhonov.is_finite() || tikhonov < 0.0 {
        grana_log::error!(target: "grana::deconvolve", "the deconvolution settings lie outside their ranges");
        grana_log::alert!("{}", console::deconvolve_settings(language));
        return Some(ExitCode::FAILURE);
    }
    let settings = grana_stitch::Settings::new(iterations, tikhonov);
    let dataset = match grana_stitch::load_bdv(std::path::Path::new(xml), timepoint, &|_| {
        psf.clone()
    }) {
        Ok(dataset) => dataset,
        Err(detail) => {
            grana_log::error!(target: "grana::deconvolve", %detail, "failed to read the BDV dataset");
            grana_log::alert!(
                "{}",
                console::deconvolve_failed(language, &detail.to_string())
            );
            return Some(ExitCode::FAILURE);
        }
    };
    let views = dataset.views().len();
    match grana_stitch::deconvolve_to(
        &dataset,
        &PathBuf::from(output),
        timepoint as u32,
        0,
        &settings,
        &grana_exec::Cancel::new(),
    ) {
        Ok(summary) => {
            grana_log::info!(
                target: "grana::deconvolve",
                output = %output,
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
            grana_log::out!("{}", output);
            Some(ExitCode::SUCCESS)
        }
        Err(error) => {
            grana_log::error!(target: "grana::deconvolve", %error, "the deconvolution failed");
            grana_log::alert!(
                "{}",
                console::deconvolve_failed(language, &error.to_string())
            );
            Some(ExitCode::FAILURE)
        }
    }
}
