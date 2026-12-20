use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use grana_event::{Control as Input, Stage, Stream};
use grana_optics::{Psf, PsfParams};

use crate::command::DeconvolveArgs;
use crate::{Code, Error};

type PsfTable = BTreeMap<u32, (Psf, String)>;

pub(crate) fn run(arguments: DeconvolveArgs) -> Result<String, Error> {
    grana_log::memory::reset_peak();
    let events = arguments.events;
    let control = arguments.control;
    let gpu = crate::resources::mib_bytes(
        arguments.gpu_budget,
        "--gpu-budget",
        "pass --gpu-budget 512",
    )?;
    let gpu_budget = gpu.unwrap_or(grana_restore::DEFAULT_JOINT_BUDGET);
    let memory = crate::resources::mib_bytes(
        arguments.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
    )?;
    let jobs = crate::resources::job_limit(arguments.jobs, 8, "--jobs", "pass --jobs 1..8")?;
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
            let hint = match input.cancelled() {
                true => None,
                false => Some(
                    "lower --jobs or raise --gpu-budget/--memory-budget, then rerun with --resume",
                ),
            };
            let cancelled = input.cancelled();
            let detail = error.to_string();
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

fn parse_psf_entries(
    entries: &[String],
) -> Result<(Option<PathBuf>, BTreeMap<u32, PathBuf>), Error> {
    let mut bare = None;
    let mut mapped = BTreeMap::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(Error::invalid_hint(
                "--psf needs a path or CHANNEL=FILE",
                "pass --psf <file> or --psf CHANNEL=FILE",
            ));
        }
        let mapping = trimmed.split_once('=').and_then(|(left, right)| {
            left.trim()
                .parse::<u32>()
                .ok()
                .map(|channel| (channel, right.trim().to_string()))
        });
        if let Some((channel, file)) = mapping {
            if file.is_empty() {
                return Err(Error::invalid_hint(
                    format!("--psf {channel}= names no file"),
                    "pass --psf CHANNEL=FILE with a toml psf path",
                ));
            }
            if mapped.insert(channel, PathBuf::from(file)).is_some() {
                return Err(Error::invalid_hint(
                    format!("--psf maps channel {channel} twice"),
                    "map each channel to one psf file",
                ));
            }
        } else {
            if bare.is_some() {
                return Err(Error::invalid_hint(
                    "only one unmapped --psf file can be given",
                    "map extra psf files with --psf CHANNEL=FILE",
                ));
            }
            bare = Some(PathBuf::from(trimmed));
        }
    }
    Ok((bare, mapped))
}

fn read_psf(path: &Path) -> Result<(Psf, String), Error> {
    let bytes = std::fs::read(path).map_err(|error| {
        Error::failed(format!(
            "failed to read the point spread function {}: {error}",
            path.display()
        ))
    })?;
    let psf = Psf::read_file(path).map_err(|detail| {
        Error::failed(format!(
            "failed to read the point spread function {}: {detail}",
            path.display()
        ))
    })?;
    Ok((
        psf,
        format!("file:{}", hex(&grana_file::sha256_bytes(&bytes))),
    ))
}

fn resolve_psf(arguments: &DeconvolveArgs, selected: &[u32]) -> Result<(PsfTable, String), Error> {
    let mut entries = BTreeMap::new();
    if !arguments.psf.is_empty() {
        if arguments.na.is_some() || arguments.wavelength.is_some() {
            return Err(Error::invalid_hint(
                "pass either --psf or --na/--wavelength, not both",
                "pass --psf <file>, or --na and --wavelength",
            ));
        }
        let (bare, mapped) = parse_psf_entries(&arguments.psf)?;
        let selected_list = selected
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        for channel in mapped.keys() {
            if !selected.contains(channel) {
                return Err(Error::invalid_hint(
                    format!("--psf maps channel {channel}, not selected ({selected_list})"),
                    "map selected channels or add it to --channel",
                ));
            }
        }
        let mut files: BTreeMap<PathBuf, (Psf, String)> = BTreeMap::new();
        for &channel in selected {
            let path = if let Some(path) = mapped.get(&channel) {
                path.clone()
            } else if let Some(path) = &bare {
                path.clone()
            } else {
                return Err(Error::invalid_hint(
                    format!("no psf mapped to channel {channel}"),
                    "pass --psf <file> or --psf CHANNEL=FILE for every selected channel",
                ));
            };
            if !files.contains_key(&path) {
                files.insert(path.clone(), read_psf(&path)?);
            }
            let held = files
                .get(&path)
                .expect("the point spread function was read into the cache");
            entries.insert(channel, held.clone());
        }
    } else {
        let (Some(na), Some(wavelength)) = (arguments.na, arguments.wavelength) else {
            return Err(Error::invalid_hint(
                "pass --psf or both --na and --wavelength",
                "e.g. --na 1.4 --wavelength 0.52",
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
                "optical parameters out of range",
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
        let psf = Psf::theoretical(params);
        for &channel in selected {
            entries.insert(channel, (psf.clone(), key.clone()));
        }
    }
    let key = selected
        .iter()
        .map(|channel| {
            let held = entries
                .get(channel)
                .expect("every selected channel holds a point spread function");
            format!("{channel}={}", held.1)
        })
        .collect::<Vec<_>>()
        .join("|");
    Ok((entries, key))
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
    let (psfs, psf_key) = resolve_psf(&arguments, &selected)?;
    grana_plan::validate_target(
        "deconvolve",
        &arguments.output,
        grana_plan::Shape::Directory,
    )
    .map_err(|error| Error::failed(error.to_string()))?;
    let settings = grana_stitch::Settings::new(arguments.iterations, arguments.tikhonov);
    let cancel = grana_sync::Cancel::new();
    let dataset = {
        let lookup = |channel: u32| {
            psfs.get(&channel)
                .expect("every selected channel has a point spread function")
                .0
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
        grana_plan::Plan::new("deconvolve", &arguments.output, fingerprint.clone(), state)
            .step(
                "open",
                format!("{views} views t={} ch={channel_list}", arguments.timepoint),
            )
            .step(
                "prepare",
                format!(
                    "{} iterations damping={}",
                    arguments.iterations, arguments.tikhonov
                ),
            )
            .step("register", "map views onto joint grid")
            .step("restore", "joint Richardson-Lucy")
            .step("resources", {
                let mut resources = format!("gpu_mib={}", gpu_budget >> 20);
                if let Some(memory) = memory_budget {
                    resources.push_str(&format!(" mem_mib={}", memory >> 20));
                }
                if let Some(jobs) = jobs {
                    resources.push_str(&format!(" jobs={jobs}"));
                }
                resources
            })
            .step(
                "write",
                match arguments.scene {
                    true => format!(
                        "scene views={views} channels={} {}",
                        selected.len(),
                        arguments.output.display()
                    ),
                    false => format!("ome-zarr {}", arguments.output.display()),
                },
            );
    if saved > 0 {
        plan = plan.step(
            "resume",
            format!("chunks={chunks} iterations={}", iterations.unwrap_or(0)),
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
                stream.emit("retry", format!("ch={channel} attempt={attempt} {detail}"));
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
                        "budget",
                        format!(
                            "action=shrink ch={channel} edge={edge} prev={previous} bytes={bytes} total={total_bytes} budget={budget_bytes}"
                        ),
                    );
                }
                if edge != 0 {
                    last_edge = Some((channel, edge));
                }
                stream.emit(
                    "chunk",
                    format!(
                        "ch={channel} edge={edge} bytes={bytes} total={total_bytes} budget={budget_bytes}"
                    ),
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
        return Err(Error::failed(detail).coded(Code::Budget));
    }
    let summary = outcome.map_err(|error| {
        if input.cancelled() {
            Error::failed("cancelled").coded(Code::Cancelled)
        } else {
            Error::failed(format!("deconvolve failed: {error}"))
        }
    })?;
    grana_metric::observe_gpu(summary.peak_gpu_bytes());
    if let Some(budget) = memory_budget {
        let peak = grana_log::memory::meter().peak;
        if peak > budget {
            return Err(Error::failed(format!(
                "deconvolve exceeded memory budget: mem_peak={peak} mem_budget={budget}; lower --jobs, raise --memory-budget or shrink the volume, then --resume"
            ))
            .coded(Code::Budget));
        }
    }
    if summary.peak_gpu_bytes() > gpu_budget {
        return Err(Error::failed(format!(
            "deconvolve exceeded gpu budget: gpu_peak={} gpu_budget={gpu_budget}; raise --gpu-budget, lower --jobs or shrink the timepoint, then --resume",
            summary.peak_gpu_bytes()
        ))
        .coded(Code::Budget));
    }
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(Error::failed("cancelled").coded(Code::Cancelled));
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
        channels = %channel_list,
        views,
        "the deconvolved volume was written"
    );
    grana_artifact::record_path_with("deconvolve", &arguments.output, Some(&fingerprint))
        .map_err(|error| Error::failed(format!("the deconvolution finished but {error}")))?;
    Ok(format!(
        "{} size={}x{}x{} ch={channel_list} views={views} levels={} bytes={}\n",
        arguments.output.display(),
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.levels(),
        summary.bytes()
    ))
}
