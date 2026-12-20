use grana_event::{Control as Input, Stage, Stream};
use grana_optics::{Psf, PsfParams};

use crate::Error;
use crate::command::DeconvolveArgs;

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let gpu = crate::resources::mib_bytes(
        arguments.gpu_budget,
        "--gpu-budget",
        "pass a positive graphics budget in MiB such as --gpu-budget 512",
    )?;
    let gpu_budget = gpu.unwrap_or(grana_restore::DEFAULT_JOINT_BUDGET);
    let memory = crate::resources::mib_bytes(
        arguments.memory_budget,
        "--memory-budget",
        "pass a positive memory budget in MiB such as --memory-budget 4096",
    )?;
    let jobs = crate::resources::job_limit(
        arguments.jobs,
        8,
        "--jobs",
        "pass a concurrency limit between 1 and 8 such as --jobs 2",
    )?;
    if let Some(limit) = jobs {
        grana_exec::limit(limit);
    }
    let limits = crate::resources::Limits {
        gpu: Some(gpu_budget),
        memory,
        jobs,
    };
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start(format!("deconvolve {}", arguments.xml.display()));
    match execute(arguments, &mut stream, &mut input, gpu_budget, memory, jobs) {
        Ok(text) => {
            crate::resources::report(&mut stream, limits, 0);
            stream.done(false);
            stream.line(text);
            Ok(stream.finish())
        }
        Err(error) => {
            input.poll_cancel(&mut stream);
            if input.cancelled() {
                stream.done(true);
            } else {
                crate::resources::evict_decode(&mut stream, "deconvolve-failure");
                crate::resources::report(&mut stream, limits, 0);
                stream.failed(&error);
            }
            let hint = match input.cancelled() {
                true => None,
                false => Some(
                    "lower --jobs or raise --gpu-budget/--memory-budget to fit the device or host memory, then rerun with --resume to continue from the last verified iteration",
                ),
            };
            let detail = error.to_string();
            let streaming = stream.streaming();
            let output = stream.finish();
            Err(error.with_hint(hint).streamed(detail, output, streaming))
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
    gpu_budget: u64,
    memory_budget: Option<u64>,
    jobs: Option<usize>,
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
    let cancel = grana_sync::Cancel::new();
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
    let voxels = u64::from(extent.x())
        .saturating_mul(u64::from(extent.y()))
        .saturating_mul(u64::from(extent.z()));
    let host_need = voxels.saturating_mul(12);
    if let Some(budget) = memory_budget
        && host_need >= budget
    {
        return Err(Error::hinted(
            format!(
                "the deconvolution needs at least {:.1} MiB of host memory for its full volume buffers, above the {:.1} MiB --memory-budget",
                host_need as f64 / (1024.0 * 1024.0),
                budget as f64 / (1024.0 * 1024.0)
            ),
            "raise --memory-budget, lower --jobs or process a smaller timepoint or extent, then rerun with --resume",
        ));
    }
    let fingerprint = grana_plan::Fingerprint::new("deconvolve")
        .field("xml", xml_digest)
        .field("timepoint", arguments.timepoint.to_string())
        .field("iterations", arguments.iterations.to_string())
        .field("tikhonov", arguments.tikhonov.to_bits().to_string())
        .field("psf", psf_key)
        .field("gpu_budget", gpu_budget.to_string())
        .field("memory_budget", memory_budget.unwrap_or(0).to_string())
        .field("jobs", jobs.unwrap_or(0).to_string())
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
                "resources",
                format!(
                    "gpu_budget_bytes={gpu_budget} memory_budget_bytes={} jobs={}",
                    memory_budget.unwrap_or(0),
                    jobs.unwrap_or(0)
                ),
            )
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
    let mut current: Option<grana_stitch::Stage> = None;
    let mut budget_failure: Option<String> = None;
    let monitor = |stream: &mut Stream,
                   cancel: &grana_sync::Cancel,
                   budget_failure: &mut Option<String>| {
        let Some(budget) = memory_budget else {
            return;
        };
        let live = crate::resources::live_memory();
        if live <= budget {
            return;
        }
        crate::resources::evict_decode(stream, "deconvolve-memory");
        let live = crate::resources::live_memory();
        if live > budget && budget_failure.is_none() {
            *budget_failure = Some(format!(
                "the deconvolution exceeded the memory budget: live_bytes={live} budget_bytes={budget}; lower --jobs, raise --memory-budget or process a smaller timepoint/extent, then rerun with --resume"
            ));
            cancel.trigger();
        }
    };
    let mut notify = |update: grana_stitch::DeconvolveUpdate| {
        input.poll_cancel(stream);
        if input.cancelled() {
            cancel.trigger();
        }
        match update {
            grana_stitch::DeconvolveUpdate::Progress(stage, done, total) => {
                monitor(stream, &cancel, &mut budget_failure);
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
            }
            grana_stitch::DeconvolveUpdate::Retry { attempt, detail } => {
                grana_metric::retry();
                crate::resources::evict_decode(stream, "deconvolve-retry");
                monitor(stream, &cancel, &mut budget_failure);
                stream.emit("retry", format!("tile attempt={attempt} {detail}"));
            }
            grana_stitch::DeconvolveUpdate::Plan {
                edge,
                bytes,
                budget_bytes,
            } => {
                if bytes > budget_bytes {
                    stream.emit(
                        "budget",
                        format!(
                            "action=shrink tile_edge={edge} bytes={bytes} budget_bytes={budget_bytes}"
                        ),
                    );
                }
                stream.emit(
                    "chunk",
                    format!("plan edge={edge} bytes={bytes} budget_bytes={budget_bytes}"),
                );
                monitor(stream, &cancel, &mut budget_failure);
            }
        }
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
        gpu_budget,
        memory_budget,
    };
    let outcome = grana_stitch::deconvolve_to(&request, &cancel, &mut notify);
    drop(notify);
    if let Some(detail) = budget_failure.take() {
        return Err(Error::failed(detail));
    }
    let summary = outcome.map_err(|error| {
        if input.cancelled() {
            Error::failed("cancelled")
        } else {
            Error::failed(format!("the multi-view deconvolution failed: {error}"))
        }
    })?;
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    grana_metric::observe_gpu(summary.peak_gpu_bytes());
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
