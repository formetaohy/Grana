use serde::Serialize;

use grana_optics::{Psf, PsfParams};

use crate::Error;
use crate::command::DeconvolveArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct DeconvolveResult {
    output: String,
    width: u32,
    height: u32,
    depth: u32,
    views: usize,
    levels: usize,
    bytes: u64,
}

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<Reply, Error> {
    let psf = match arguments.psf {
        Some(path) => {
            if arguments.na.is_some() || arguments.wavelength.is_some() {
                return Err(Error::invalid(
                    "pass either a point spread function file or optical parameters",
                ));
            }
            Psf::read_file(&path).map_err(|detail| {
                Error::failed(format!(
                    "failed to read the point spread function: {detail}"
                ))
            })?
        }
        None => {
            let (Some(na), Some(wavelength)) = (arguments.na, arguments.wavelength) else {
                return Err(Error::invalid(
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
                return Err(Error::invalid(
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
        return Err(Error::invalid(
            "the deconvolution settings lie outside their ranges (1 to 1000 iterations, finite non-negative damping)",
        ));
    }
    let settings = grana_stitch::Settings::new(arguments.iterations, arguments.tikhonov);
    let dataset = grana_stitch::load_bdv(&arguments.xml, arguments.timepoint, &|_| psf.clone())
        .map_err(|detail| Error::failed(format!("failed to read the BDV dataset: {detail}")))?;
    let views = dataset.views().len();
    let summary = grana_stitch::deconvolve_to(
        &dataset,
        &arguments.output,
        arguments.timepoint as u32,
        0,
        &settings,
        &grana_exec::Cancel::new(),
    )
    .map_err(|error| Error::failed(format!("the multi-view deconvolution failed: {error}")))?;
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
    let output = arguments.output.display().to_string();
    let text = format!(
        "deconvolved {}x{}x{} {views} views {} levels {mebibytes:.1} MiB\n{output}\n",
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.levels(),
    );
    Reply::new(
        text,
        DeconvolveResult {
            output,
            width: summary.width(),
            height: summary.height(),
            depth: summary.depth(),
            views,
            levels: summary.levels(),
            bytes: summary.bytes(),
        },
    )
}
