use grana_event::{Control as Input, Stage, Stream};
use grana_optics::{Psf, PsfParams};

use crate::Error;
use crate::command::DeconvolveArgs;

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start(format!("deconvolve {}", arguments.xml.display()));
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
    arguments: DeconvolveArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
    stream.stage(Stage::Open);
    let psf = match arguments.psf {
        Some(path) => {
            if arguments.na.is_some() || arguments.wavelength.is_some() {
                return Err(Error::invalid_hint(
                    "pass either a point spread function file or optical parameters",
                    "pass either --psf <file> or both --na and --wavelength, not both forms",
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
                return Err(Error::invalid_hint(
                    "pass either --psf or both --na and --wavelength",
                    "pass --psf <file> or both --na and --wavelength",
                ));
            };
            let Some(params) = PsfParams::checked(
                na,
                wavelength,
                arguments.immersion,
                arguments.sample,
                arguments.depth,
            ) else {
                return Err(Error::invalid_hint(
                    "the optical parameters lie outside their physical ranges",
                    "check --na, --wavelength, --immersion, --sample and --depth",
                ));
            };
            Psf::theoretical(params)
        }
    };
    if !(1..=1000).contains(&arguments.iterations)
        || !arguments.tikhonov.is_finite()
        || arguments.tikhonov < 0.0
    {
        return Err(Error::invalid_hint(
            "the deconvolution settings lie outside their ranges (1 to 1000 iterations, finite non-negative damping)",
            "use 1 to 1000 iterations and a finite non-negative --tikhonov",
        ));
    }
    let settings = grana_stitch::Settings::new(arguments.iterations, arguments.tikhonov);
    let cancel = input.cancel().clone();
    let dataset = grana_stitch::load_bdv(&arguments.xml, arguments.timepoint, &|_| psf.clone())
        .map_err(|detail| {
            Error::hinted(
                format!("failed to read the BDV dataset: {detail}"),
                "check the BDV xml path, its referenced dataset files and --timepoint",
            )
        })?;
    let views = dataset.views().len();
    let mut current = None;
    let mut progress = |stage: grana_stitch::Stage, done: usize, total: usize| {
        input.poll_cancel(stream);
        if current != Some(stage) {
            current = Some(stage);
            stream.stage(match stage {
                grana_stitch::Stage::Prepare => Stage::Prepare,
                grana_stitch::Stage::Register => Stage::Register,
                grana_stitch::Stage::Restore => Stage::Restore,
                grana_stitch::Stage::Write => Stage::Write,
            });
        }
        stream.progress(stage.name(), done, total);
    };
    let summary = grana_stitch::deconvolve_to(
        &dataset,
        &arguments.output,
        arguments.timepoint as u32,
        0,
        &settings,
        &cancel,
        &mut progress,
    )
    .map_err(|error| {
        if cancel.cancelled() {
            Error::failed("cancelled")
        } else {
            Error::failed(format!("the multi-view deconvolution failed: {error}"))
        }
    })?;
    drop(progress);
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    grana_log::info!(
        target: "grana::deconvolve",
        output = %arguments.output.display(),
        width = summary.width(),
        height = summary.height(),
        depth = summary.depth(),
        views,
        "the deconvolved volume was written"
    );
    grana_artifact::record_path("deconvolve", &arguments.output)
        .map_err(|error| Error::failed(format!("the deconvolution finished but {error}")))?;
    let mebibytes = summary.bytes() as f64 / (1024.0 * 1024.0);
    Ok(format!(
        "deconvolved {}x{}x{} {views} views {} levels {mebibytes:.1} MiB\n{}\n",
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.levels(),
        arguments.output.display()
    ))
}
