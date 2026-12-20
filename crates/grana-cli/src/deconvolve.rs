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
            let streaming = stream.streaming();
            let output = stream.finish();
            Err(error.streamed(detail, output, streaming))
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn execute(
    arguments: DeconvolveArgs,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
    stream.stage(Stage::Open);
    let xml_bytes = std::fs::read(&arguments.xml).map_err(|error| {
        Error::hinted(
            format!(
                "failed to read the BDV xml {}: {error}",
                arguments.xml.display()
            ),
            "check the BDV xml path and its permissions",
        )
    })?;
    let xml_digest = hex(&grana_file::sha256_bytes(&xml_bytes));
    let (psf, psf_key) = match &arguments.psf {
        Some(path) => {
            if arguments.na.is_some() || arguments.wavelength.is_some() {
                return Err(Error::invalid_hint(
                    "pass either a point spread function file or optical parameters",
                    "pass either --psf <file> or both --na and --wavelength, not both forms",
                ));
            }
            let bytes = std::fs::read(path).map_err(|error| {
                Error::failed(format!(
                    "failed to read the point spread function {}: {error}",
                    path.display()
                ))
            })?;
            let psf = Psf::read_file(path).map_err(|detail| {
                Error::failed(format!(
                    "failed to read the point spread function: {detail}"
                ))
            })?;
            (
                psf,
                format!("file:{}", hex(&grana_file::sha256_bytes(&bytes))),
            )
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
            let key = format!(
                "params:{}:{}:{}:{}:{}",
                na.to_bits(),
                wavelength.to_bits(),
                arguments.immersion.to_bits(),
                arguments.sample.to_bits(),
                arguments.depth.to_bits()
            );
            (Psf::theoretical(params), key)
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
    grana_plan::validate_target(
        "deconvolve",
        &arguments.output,
        grana_plan::Shape::Directory,
    )
    .map_err(|error| Error::failed(error.to_string()))?;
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
    let mut view_key = String::new();
    for view in dataset.views() {
        let source = view.source();
        let metadata = source
            .path()
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|metadata| format!("{}:{}", metadata.len(), grana_file::modified(&metadata)))
            .unwrap_or_default();
        view_key.push_str(&format!("|{}|{}|{metadata}", source.label(), view.series()));
    }
    let extent = dataset.extent();
    let spacing = dataset.spacing();
    let fingerprint = grana_plan::Fingerprint::new("deconvolve")
        .field("xml", xml_digest)
        .field("timepoint", arguments.timepoint.to_string())
        .field("iterations", arguments.iterations.to_string())
        .field("tikhonov", arguments.tikhonov.to_bits().to_string())
        .field("psf", psf_key)
        .field("views", view_key)
        .field(
            "extent",
            format!("{}:{}:{}", extent.x(), extent.y(), extent.z()),
        )
        .field(
            "spacing",
            format!("{}:{}:{}", spacing.x(), spacing.y(), spacing.z()),
        )
        .field("origin", format!("{:?}", dataset.origin()))
        .finish();
    let chunks = match arguments.resume {
        true => grana_format::zarr::resume_chunks(&arguments.output, &fingerprint),
        false => 0,
    };
    let iterations = match arguments.resume {
        true => grana_stitch::saved_iterations(&arguments.output, &fingerprint),
        false => None,
    };
    let saved = chunks + iterations.map_or(0, |iteration| (iteration as usize).max(1));
    let state = match grana_plan::State::of("deconvolve", &arguments.output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if saved > 0 => grana_plan::State::Resume,
        other => other,
    };
    let mut plan =
        grana_plan::Plan::new("deconvolve", &arguments.output, fingerprint.clone(), state)
            .step(
                "open",
                format!("{} views at timepoint {}", views, arguments.timepoint),
            )
            .step(
                "prepare",
                format!(
                    "{} iterations damping {}",
                    arguments.iterations, arguments.tikhonov
                ),
            )
            .step("register", "map registered views onto the joint grid")
            .step("restore", "run joint Richardson-Lucy iterations")
            .step(
                "write",
                format!("write ome-zarr to {}", arguments.output.display()),
            );
    if saved > 0 {
        plan = plan.step(
            "resume",
            format!(
                "{chunks} verified chunks and {} verified iterations",
                iterations.unwrap_or(0)
            ),
        );
    }
    stream.emit("plan", plan.event());
    if arguments.dry_run {
        return Ok(plan.dry_run());
    }
    if state == grana_plan::State::UpToDate {
        return Ok(plan.up_to_date());
    }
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
    let request = grana_stitch::DeconvolveRequest {
        dataset: &dataset,
        output: &arguments.output,
        time: arguments.timepoint as u32,
        channel: 0,
        settings: &settings,
        resume: Some(grana_format::zarr::Resume::new(
            &fingerprint,
            arguments.resume,
        )),
    };
    let summary =
        grana_stitch::deconvolve_to(&request, &cancel, &mut progress).map_err(|error| {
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
    if summary.resumed() > 0 {
        stream.emit("resumed", summary.resumed());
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
    grana_artifact::record_path_with("deconvolve", &arguments.output, Some(&fingerprint))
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
