use std::path::Path;

use grana_optics::{Psf, PsfParams};

use crate::Error;
use crate::command::DeconvolveArgs;

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<String, Error> {
    let psf = match arguments.psf {
        Some(path) => {
            if arguments.na.is_some() || arguments.wavelength.is_some() {
                return Err(Error::command(
                    "pass either a point spread function file or optical parameters",
                ));
            }
            Psf::read_file(&path).map_err(|detail| {
                Error::command(format!(
                    "failed to read the point spread function: {detail}"
                ))
            })?
        }
        None => {
            let (Some(na), Some(wavelength)) = (arguments.na, arguments.wavelength) else {
                return Err(Error::command(
                    "pass either --psf or both --na and --wavelength",
                ));
            };
            let Some(params) = PsfParams::checked(
                na,
                wavelength,
                arguments.immersion,
                arguments.sample,
                arguments.depth,
            ) else {
                return Err(Error::command(
                    "the optical parameters lie outside their physical ranges",
                ));
            };
            Psf::theoretical(params)
        }
    };
    if !(1..=1000).contains(&arguments.iterations)
        || !arguments.tikhonov.is_finite()
        || arguments.tikhonov < 0.0
    {
        return Err(Error::command(
            "the deconvolution settings lie outside their ranges (1 to 1000 iterations, finite non-negative damping)",
        ));
    }
    let settings = grana_stitch::Settings::new(arguments.iterations, arguments.tikhonov);
    let dataset = grana_stitch::load_bdv(&arguments.xml, arguments.timepoint, &|_| psf.clone())
        .map_err(|detail| Error::command(format!("failed to read the BDV dataset: {detail}")))?;
    let views = dataset.views().len();
    let summary = grana_stitch::deconvolve_to(
        &dataset,
        &arguments.output,
        arguments.timepoint as u32,
        0,
        &settings,
        &grana_exec::Cancel::new(),
    )
    .map_err(|error| Error::command(format!("the multi-view deconvolution failed: {error}")))?;
    grana_log::info!(
        target: "grana::deconvolve",
        output = %arguments.output.display(),
        width = summary.width(),
        height = summary.height(),
        depth = summary.depth(),
        views,
        "the deconvolved volume was written"
    );
    let mebibytes = summary.bytes() as f64 / (1024.0 * 1024.0);
    Ok(format!(
        "deconvolved {}x{}x{} {views} views {} levels {mebibytes:.1} MiB\n{}\n",
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.levels(),
        Path::new(&arguments.output).display()
    ))
}
