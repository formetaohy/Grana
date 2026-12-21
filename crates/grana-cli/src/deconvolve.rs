mod optics;

use grana_event::{Control as Input, Event, Stage, Stream};

use crate::command::DeconvolveArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<String, Error> {
    grana_log::memory::reset_peak();
    let events = arguments.execution.events;
    let control = arguments.execution.control;
    let gpu = crate::resources::mib_bytes(
        arguments.resources.gpu_budget,
        "--gpu-budget",
        "pass --gpu-budget 512",
    )?;
    let gpu_budget = gpu.unwrap_or(grana_restore::DEFAULT_JOINT_BUDGET);
    let memory = crate::resources::mib_bytes(
        arguments.resources.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
    )?;
    let jobs =
        crate::resources::job_limit(arguments.resources.jobs, 16, "--jobs", "pass --jobs 1..16")?;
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
    stream.start("deconvolve", arguments.xml.display());
    match execute(arguments, &mut stream, &mut input, gpu_budget, memory, jobs) {
        Ok(text) => {
            let over = crate::resources::report(&mut stream, limits, 0);
            if over {
                let metrics = grana_metric::Metrics::capture();
                let detail = match memory {
                    Some(budget) if metrics.peak_memory_bytes() > budget => format!(
                        "deconvolve exceeded memory budget: mem_peak={} mem_budget={budget}; lower --jobs, raise --memory-budget or shrink the volume, then --resume",
                        metrics.peak_memory_bytes()
                    ),
                    _ => format!(
                        "deconvolve exceeded gpu budget: gpu_peak={} gpu_budget={gpu_budget}; raise --gpu-budget, lower --jobs or shrink the timepoint, then --resume",
                        metrics.peak_gpu_bytes()
                    ),
                };
                stream.failed(&detail);
                let streaming = stream.streaming();
                let output = stream.finish();
                let message = detail.clone();
                return Err(Error::failed(detail)
                    .coded(Code::Budget)
                    .with_hint(Some(
                        "raise --gpu-budget/--memory-budget or lower --jobs, then rerun with --resume",
                    ))
                    .streamed(message, output, streaming));
            }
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
            let cancelled = input.cancelled();
            let detail = error.to_string();
            let hint = if cancelled {
                None
            } else {
                crate::recovery::text_hint(crate::recovery::Command::Deconvolve, &detail)
            };
            let streaming = stream.streaming();
            let output = stream.finish();
            let error = match cancelled {
                true => error.coded(Code::Cancelled),
                false => error,
            };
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

fn parse_channels(values: &[String], available: &[u32]) -> Result<Vec<u32>, Error> {
    let mut tokens = Vec::new();
    for value in values {
        for part in value.split(',') {
            let part = part.trim();
            if !part.is_empty() {
                tokens.push(part);
            }
        }
    }
    if tokens.is_empty() {
        return Err(Error::invalid_hint(
            "--channel needs a channel id or all",
            "pass --channel 0,1 or --channel all",
        ));
    }
    if tokens.iter().any(|token| token.eq_ignore_ascii_case("all")) {
        if tokens.len() != 1 {
            return Err(Error::invalid_hint(
                "--channel all cannot be combined with ids",
                "pass --channel all or a comma separated id list",
            ));
        }
        return Ok(available.to_vec());
    }
    let list = available
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let mut selected = Vec::with_capacity(tokens.len());
    for token in tokens {
        let id: u32 = token.parse().map_err(|_| {
            Error::invalid_hint(
                format!("channel `{token}` is not an id or `all`"),
                "pass --channel <id>, comma separated ids or all",
            )
        })?;
        if !available.contains(&id) {
            return Err(Error::invalid_hint(
                format!("channels available: {list}; channel {id} requested"),
                "choose a listed channel or pass --channel all",
            ));
        }
        if selected.contains(&id) {
            return Err(Error::invalid_hint(
                format!("channel {id} selected more than once"),
                "list each channel once",
            ));
        }
        selected.push(id);
    }
    Ok(selected)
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
                "failed to read BDV xml {}: {error}",
                arguments.xml.display()
            ),
            "check the BDV xml path and permissions",
        )
        .coded(Code::Input)
    })?;
    let xml_digest = hex(&grana_file::sha256_bytes(&xml_bytes));
    if !(1..=1000).contains(&arguments.iterations)
        || !arguments.tikhonov.is_finite()
        || arguments.tikhonov < 0.0
    {
        return Err(Error::invalid_hint(
            "deconvolution settings out of range",
            "pass --iterations 1..1000 and a finite non-negative --tikhonov",
        ));
    }
    let data = grana_format::bdv::xml::parse(&arguments.xml).map_err(|error| {
        Error::hinted(
            format!("failed to parse BDV dataset: {error}"),
            "check the BDV xml and its referenced dataset files",
        )
        .coded(Code::Input)
    })?;
    let mut available = data
        .setups
        .iter()
        .map(|setup| setup.channel_id())
        .collect::<Vec<_>>();
    available.sort_unstable();
    available.dedup();
    let selected = parse_channels(&arguments.channel, &available)?;
    let (psfs, psf_key) = optics::resolve(
        &optics::Optics {
            psf: &arguments.psf,
            na: &arguments.na,
            wavelength: &arguments.wavelength,
            immersion: &arguments.immersion,
            sample: &arguments.sample,
            depth: &arguments.depth,
        },
        &selected,
    )?;
    grana_plan::validate_target(
        "deconvolve",
        &arguments.output,
        grana_plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::failed(error.to_string())
            .coded(Code::Output)
            .with_hint(Some(
                "choose an output folder path ending in .zarr or an .ozx archive",
            ))
    })?;
    let settings = grana_stitch::Settings::new(arguments.iterations, arguments.tikhonov);
    let cancel = grana_sync::Cancel::new();
    let dataset = {
        let lookup = |channel: u32| {
            psfs.get(&channel)
                .expect("every selected channel has a point spread function")
                .psf()
                .clone()
        };
        grana_stitch::load(
            &arguments.xml,
            &data,
            arguments.timepoint,
            &selected,
            &lookup,
        )
    }
    .map_err(|detail| {
        Error::hinted(
            format!("failed to load BDV dataset: {detail}"),
            "check the BDV files, --timepoint, --channel and --psf",
        )
        .coded(Code::Input)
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
        view_key.push_str(&format!(
            "|{}|{}|{}|{metadata}",
            view.group(),
            source.label(),
            view.series()
        ));
    }
    let channel_list = selected
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let extent = dataset.extent();
    let spacing = dataset.spacing();
    let optics_summaries = selected
        .iter()
        .map(|channel| {
            psfs.get(channel)
                .expect("every selected channel has a point spread function")
                .fields(*channel, spacing, extent.z())
        })
        .collect::<Vec<_>>();
    let optics_steps = selected
        .iter()
        .map(|channel| {
            psfs.get(channel)
                .expect("every selected channel has a point spread function")
                .describe(*channel, spacing, extent.z())
        })
        .collect::<Vec<_>>();
    let fingerprint = grana_plan::Fingerprint::new("deconvolve")
        .field("xml", xml_digest)
        .field("timepoint", arguments.timepoint.to_string())
        .field("channels", channel_list.clone())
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
        .field("scene", arguments.scene.to_string())
        .finish();
    let chunks = match arguments.resume {
        true => grana_format::zarr::resume_chunks(&arguments.output, &fingerprint),
        false => 0,
    };
    let iterations = match arguments.resume {
        true => {
            let mut total = 0u32;
            let mut found = false;
            for channel in &selected {
                if let Some(saved) =
                    grana_stitch::saved_iterations(&arguments.output, &fingerprint, *channel)
                {
                    found = true;
                    total = total.saturating_add(saved);
                }
            }
            found.then_some(total)
        }
        false => None,
    };
    let saved = chunks + iterations.map_or(0, |iteration| (iteration as usize).max(1));
    let state = match grana_plan::State::of("deconvolve", &arguments.output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if saved > 0 => grana_plan::State::Resume,
        other => other,
    };
    let mut plan =
        grana_plan::Plan::new("deconvolve", &arguments.output, fingerprint.clone(), state).step(
            "open",
            format!(
                "{views} views, timepoint {}, channels {channel_list}",
                arguments.timepoint
            ),
        );
    for step in &optics_steps {
        plan = plan.step("optics", step.clone());
    }
    let mut plan = plan
        .step(
            "prepare",
            format!(
                "{} iterations, damping {}",
                arguments.iterations, arguments.tikhonov
            ),
        )
        .step("register", "map views onto joint grid")
        .step("restore", "joint Richardson-Lucy")
        .step("resources", {
            let mut resources = format!("gpu {} MiB", gpu_budget >> 20);
            if let Some(memory) = memory_budget {
                resources.push_str(&format!(", memory {} MiB", memory >> 20));
            }
            if let Some(jobs) = jobs {
                resources.push_str(&format!(", jobs {jobs}"));
            }
            resources
        })
        .step(
            "write",
            match arguments.scene {
                true => format!(
                    "scene with {views} views and {} channels to {}",
                    selected.len(),
                    arguments.output.display()
                ),
                false => format!("ome-zarr to {}", arguments.output.display()),
            },
        );
    if saved > 0 {
        plan = plan.step(
            "resume",
            format!("chunks {}, iterations {}", chunks, iterations.unwrap_or(0)),
        );
    }
    stream.emit(crate::plan::event(&plan));
    for summary in &optics_summaries {
        let mut event = Event::new("optics");
        for (key, value) in summary {
            event = event.field(key, value);
        }
        stream.emit(event);
    }
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&plan));
    }
    let mut current: Option<grana_stitch::Stage> = None;
    let mut budget_failure: Option<String> = None;
    let mut last_edge: Option<(u32, u32)> = None;
    let monitor = |stream: &mut Stream,
                   cancel: &grana_sync::Cancel,
                   budget_failure: &mut Option<String>| {
        let Some(budget) = memory_budget else {
            return;
        };
        let live = crate::resources::live_memory();
        let peak = grana_log::memory::meter().peak;
        if live <= budget && peak <= budget {
            return;
        }
        crate::resources::evict_decode(stream, "deconvolve-memory");
        if budget_failure.is_none() {
            let over = live > budget || peak > budget;
            if over {
                *budget_failure = Some(format!(
                    "deconvolve exceeded memory budget: mem_peak={peak} live={live} mem_budget={budget}; lower --jobs, raise --memory-budget or shrink the volume, then --resume"
                ));
                cancel.trigger();
            }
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
            grana_stitch::DeconvolveUpdate::Retry {
                channel,
                attempt,
                detail,
            } => {
                grana_metric::retry();
                crate::resources::evict_decode(stream, "deconvolve-retry");
                monitor(stream, &cancel, &mut budget_failure);
                stream.emit(
                    Event::new("retry")
                        .field("ch", channel)
                        .field("attempt", attempt)
                        .field("detail", detail),
                );
            }
            grana_stitch::DeconvolveUpdate::Plan {
                channel,
                edge,
                bytes,
                total_bytes,
                budget_bytes,
            } => {
                grana_metric::observe_gpu(total_bytes);
                if edge != 0
                    && let Some((previous_channel, previous)) = last_edge
                    && previous_channel == channel
                    && edge < previous
                {
                    stream.emit(
                        Event::new("budget")
                            .field("action", "shrink")
                            .field("ch", channel)
                            .field("edge", edge)
                            .field("prev", previous)
                            .field("bytes", bytes)
                            .field("total", total_bytes)
                            .field("budget", budget_bytes),
                    );
                }
                if edge != 0 {
                    last_edge = Some((channel, edge));
                }
                stream.emit(
                    Event::new("chunk")
                        .field("ch", channel)
                        .field("edge", edge)
                        .field("bytes", bytes)
                        .field("total", total_bytes)
                        .field("budget", budget_bytes),
                );
                monitor(stream, &cancel, &mut budget_failure);
            }
            grana_stitch::DeconvolveUpdate::Gpu { bytes, .. } => {
                grana_metric::observe_gpu(bytes);
            }
        }
    };
    let request = grana_stitch::DeconvolveRequest {
        dataset: &dataset,
        output: &arguments.output,
        time: arguments.timepoint as u32,
        settings: &settings,
        resume: Some(grana_format::zarr::Resume::new(
            &fingerprint,
            arguments.resume,
        )),
        gpu_budget,
        memory_budget,
        scene: arguments.scene,
    };
    let outcome = grana_stitch::deconvolve_to(&request, &cancel, &mut notify);
    drop(notify);
    if let Some(detail) = budget_failure.take() {
        return Err(Error::failed(detail).coded(Code::Budget).with_hint(Some(
            "raise --gpu-budget/--memory-budget or lower --jobs, then rerun with --resume",
        )));
    }
    let summary = outcome.map_err(|error| {
        if input.cancelled() {
            Error::failed("cancelled").coded(Code::Cancelled)
        } else {
            let detail = format!("deconvolve failed: {error}");
            let code = crate::recovery::text_code(&detail);
            Error::hinted(
                detail,
                "check the BDV files, --channel, --psf and optics flags",
            )
            .coded(code)
        }
    })?;
    grana_metric::observe_gpu(summary.peak_gpu_bytes());
    if let Some(budget) = memory_budget {
        let peak = grana_log::memory::meter().peak;
        if peak > budget {
            return Err(Error::failed(format!(
                "deconvolve exceeded memory budget: mem_peak={peak} mem_budget={budget}; lower --jobs, raise --memory-budget or shrink the volume, then --resume"
            ))
            .coded(Code::Budget)
            .with_hint(Some(
                "raise --memory-budget or lower --jobs, then rerun with --resume",
            )));
        }
    }
    if summary.peak_gpu_bytes() > gpu_budget {
        return Err(Error::failed(format!(
            "deconvolve exceeded gpu budget: gpu_peak={} gpu_budget={gpu_budget}; raise --gpu-budget, lower --jobs or shrink the timepoint, then --resume",
            summary.peak_gpu_bytes()
        ))
        .coded(Code::Budget)
        .with_hint(Some(
            "raise --gpu-budget or lower --jobs, then rerun with --resume",
        )));
    }
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(Error::failed("cancelled").coded(Code::Cancelled));
    }
    if summary.resumed() > 0 {
        stream.emit(Event::new("resumed").field("count", summary.resumed()));
    }
    grana_log::info!(
        target: "grana::deconvolve",
        output = %arguments.output.display(),
        width = summary.width(),
        height = summary.height(),
        depth = summary.depth(),
        channels = %channel_list,
        views,
        "the deconvolved volume was written"
    );
    grana_artifact::record_path_with("deconvolve", &arguments.output, Some(&fingerprint)).map_err(
        |error| {
            Error::hinted(
                format!("the deconvolution finished but {error}"),
                "check the output folder permissions",
            )
            .coded(Code::Output)
        },
    )?;
    Ok(format!(
        "{}\n  volume {}x{}x{} voxels, {}, {}, {}, {}\n",
        arguments.output.display(),
        summary.width(),
        summary.height(),
        summary.depth(),
        crate::format::noun(selected.len(), "channel"),
        crate::format::noun(views, "view"),
        crate::format::noun(summary.levels(), "level"),
        crate::format::bytes(summary.bytes())
    ))
}
