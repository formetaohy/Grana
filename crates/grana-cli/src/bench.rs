use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use grana_bench::{
    AnalyzeScenario, BenchReport, BenchRun, CacheScenario, CheckOutcome, CheckedReport,
    CompareOutcome, Convention as SuiteConvention, DeconvolveScenario, HttpCacheScenario,
    PlateLayout, Projection as SuiteProjection, RenderScenario, S3Scenario, Scenario,
    StitchScenario, Suite, SuiteCheckOutcome, SuiteReport, Thresholds, Transport,
};
use grana_event::{Control as Input, Event, Stage, Stream};
use grana_pipeline::{Batch, BatchEvent, BatchPoll, Outcome, Plan, discover};
use grana_protocol::Protocol;
use grana_quality::{golden, image, preview};
use grana_sync::Cancel;

use crate::command::{
    BenchAnalyzeArgs, BenchBaselineCommand, BenchCheckArgs, BenchCommand, BenchCompareArgs,
    BenchRenderArgs, BenchStitchArgs, BenchSuiteArgs, ConventionArg, JobArgs, PlateLayoutArg,
    ProjectionArg, StreamArgs,
};
use crate::format::Table;
use crate::{Code, Error};

struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(kind: &str) -> Result<Self, Error> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| Error::failed(error.to_string()))?
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("grana-bench-{kind}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).map_err(|error| {
            Error::failed(format!("failed to create {}: {error}", path.display()))
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

struct CacheEnv {
    previous: Option<std::ffi::OsString>,
}

impl CacheEnv {
    fn isolate(path: &Path) -> Self {
        let previous = std::env::var_os("GRANA_PYRAMID_CACHE");
        unsafe {
            std::env::set_var("GRANA_PYRAMID_CACHE", path);
        }
        Self { previous }
    }
}

impl Drop for CacheEnv {
    fn drop(&mut self) {
        unsafe {
            match &self.previous {
                Some(value) => std::env::set_var("GRANA_PYRAMID_CACHE", value),
                None => std::env::remove_var("GRANA_PYRAMID_CACHE"),
            }
        }
    }
}

fn write_text(text: &str, path: &Path) -> Result<(), Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| {
            Error::hinted(
                format!("failed to create {}: {error}", parent.display()),
                "choose a writable output path",
            )
            .coded(Code::Output)
        })?;
    }
    std::fs::write(path, text).map_err(|error| {
        Error::hinted(
            format!("failed to write {}: {error}", path.display()),
            "choose a writable output path",
        )
        .coded(Code::Output)
    })
}

fn emit(report: &BenchReport, output: Option<PathBuf>) -> Result<String, Error> {
    let mut text = report
        .to_toml()
        .map_err(|detail| Error::failed(detail).coded(Code::Failed))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    match output {
        Some(path) => {
            write_text(&text, &path)?;
            Ok(format!("{}\n", path.display()))
        }
        None => Ok(text),
    }
}

fn positive_repeats(repeats: usize) -> Result<(), Error> {
    if repeats == 0 {
        return Err(Error::invalid_hint(
            "--repeats must be positive",
            "pass --repeats 1",
        ));
    }
    Ok(())
}

fn cancelled() -> Error {
    Error::failed("cancelled").coded(Code::Cancelled)
}

fn abort_error(mut stream: Stream, input: &mut Input, error: Error) -> Error {
    let cancelled = input.cancelled();
    let detail = error.to_string();
    if cancelled {
        stream.done(true);
    } else {
        stream.failed(&detail);
    }
    match error {
        Error::Failed { code, .. } => match stream.streaming() {
            true => Error::failed(detail).coded(code),
            false => Error::failed_with(detail, stream.finish()).coded(code),
        },
        other => other,
    }
}

fn finished(
    mut stream: Stream,
    report: &BenchReport,
    output: Option<PathBuf>,
) -> Result<String, Error> {
    let result = emit(report, output)?;
    if stream.streaming() {
        stream.line(result);
        Ok(stream.finish())
    } else {
        Ok(result)
    }
}

pub(crate) fn run(command: BenchCommand) -> Result<String, Error> {
    match command {
        BenchCommand::Render(arguments) => render(arguments),
        BenchCommand::Analyze(arguments) => analyze(arguments),
        BenchCommand::Stitch(arguments) => stitch(arguments),
        BenchCommand::Bricks(arguments) => crate::bench_bricks::run(arguments),
        BenchCommand::Suite(arguments) => suite(arguments),
        BenchCommand::Compare(arguments) => compare(arguments),
        BenchCommand::Check(arguments) => check(arguments),
        BenchCommand::Baseline { command } => baseline(command),
    }
}

fn validate_render(arguments: &BenchRenderArgs) -> Result<Vec<Option<u64>>, Error> {
    positive_repeats(arguments.repeats)?;
    if arguments.width == 0 || arguments.height == 0 {
        return Err(Error::invalid_hint(
            "--width and --height must be positive",
            "pass --width 128 --height 128",
        ));
    }
    if arguments.gpu_budget.contains(&0) {
        return Err(Error::invalid_hint(
            "--gpu-budget lists positive MiB",
            "pass --gpu-budget 64,128 or repeat --gpu-budget",
        ));
    }
    let budgets: Vec<Option<u64>> = if arguments.gpu_budget.is_empty() {
        vec![None]
    } else {
        arguments.gpu_budget.iter().copied().map(Some).collect()
    };
    for budget in budgets.iter().flatten() {
        crate::resources::mib_bytes(Some(*budget), "--gpu-budget", "pass --gpu-budget 512")?;
    }
    Ok(budgets)
}

fn render(arguments: BenchRenderArgs) -> Result<String, Error> {
    let mut stream = Stream::new(arguments.stream.events, arguments.stream.control);
    let mut input = Input::new(arguments.stream.control, Cancel::new());
    stream.start("bench-render", &arguments.input);
    match render_report(
        &arguments,
        &mut stream,
        &mut input,
        "render.png",
        None,
        None,
    ) {
        Ok(report) => {
            stream.done(false);
            finished(stream, &report, arguments.output)
        }
        Err(error) => Err(abort_error(stream, &mut input, error)),
    }
}

fn append_preview_metrics(
    run: &mut BenchRun,
    actual: &Path,
    reference: &Path,
) -> Result<(), Error> {
    let actual_frames = preview::frames(actual).map_err(Error::failed)?;
    let reference_frames = preview::frames(reference).map_err(Error::failed)?;
    if actual_frames.len() != reference_frames.len() {
        return Err(Error::failed(format!(
            "{} holds {} frame(s) where the reference holds {}",
            actual.display(),
            actual_frames.len(),
            reference_frames.len()
        )));
    }
    let count = actual_frames.len();
    let mut ssim = 0.0;
    let mut psnr = 0.0;
    let mut mae = 0.0;
    let mut correlation = 0.0;
    let mut foreground = 0.0;
    let mut luma = 0.0;
    let mut ssim_min = f64::INFINITY;
    let mut psnr_min = f64::INFINITY;
    let mut correlation_min = f64::INFINITY;
    let mut mae_max = 0.0f64;
    for (actual, reference) in actual_frames.iter().zip(&reference_frames) {
        let scores = image::compare(actual, reference).map_err(Error::failed)?;
        ssim += scores.ssim();
        psnr += scores.psnr_db();
        mae += scores.mae();
        correlation += scores.correlation();
        foreground += scores.foreground();
        luma += scores.luma();
        ssim_min = ssim_min.min(scores.ssim());
        psnr_min = psnr_min.min(scores.psnr_db());
        correlation_min = correlation_min.min(scores.correlation());
        mae_max = mae_max.max(scores.mae());
    }
    let frames = count as f64;
    run.higher("image_ssim", ssim / frames, "ratio");
    run.higher("image_psnr_db", psnr / frames, "db");
    run.lower("image_mae", mae / frames, "ratio");
    run.higher("image_correlation", correlation / frames, "ratio");
    run.higher("image_foreground", foreground / frames, "ratio");
    run.higher("image_luma", luma / frames, "ratio");
    if count > 1 {
        run.higher("image_frames", frames, "frames");
        run.higher("image_ssim_min", ssim_min, "ratio");
        run.higher("image_psnr_db_min", psnr_min, "db");
        run.higher("image_correlation_min", correlation_min, "ratio");
        run.lower("image_mae_max", mae_max, "ratio");
    }
    Ok(())
}

fn update_reference_path(actual: &Path, reference: &Path) -> Result<(), Error> {
    let frames = preview::frames(actual).map_err(Error::failed)?;
    preview::write_reference(reference, &frames).map_err(Error::failed)
}

fn embedded_orientation(path: &Path) -> Result<Option<String>, Error> {
    let bytes = std::fs::read(path)
        .map_err(|error| Error::failed(format!("failed to read {}: {error}", path.display())))?;
    let text = String::from_utf8_lossy(&bytes);
    let Some(position) = text.find(grana_volume::ORIENTATION_KEY) else {
        return Ok(None);
    };
    let rest = &text[position + grana_volume::ORIENTATION_KEY.len()..];
    let Some(tag_end) = rest.find('>') else {
        return Ok(None);
    };
    let after = &rest[tag_end + 1..];
    let Some(end) = after.find('<') else {
        return Ok(None);
    };
    let value = after[..end]
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    Ok((!value.is_empty()).then_some(value))
}

fn output_orientation(path: &Path) -> Result<Option<String>, Error> {
    if path.is_dir() {
        let entries = std::fs::read_dir(path).map_err(|error| {
            Error::failed(format!("failed to read {}: {error}", path.display()))
        })?;
        let mut frames = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                candidate.extension().and_then(|value| value.to_str()) == Some("png")
            })
            .collect::<Vec<_>>();
        frames.sort();
        let Some(first) = frames.first() else {
            return Ok(None);
        };
        return grana_raster::text(first, grana_volume::ORIENTATION_KEY).map_err(|error| {
            Error::failed(format!("failed to read {}: {error}", first.display()))
        });
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "png" => grana_raster::text(path, grana_volume::ORIENTATION_KEY)
            .map_err(|error| Error::failed(format!("failed to read {}: {error}", path.display()))),
        "svg" | "pdf" => embedded_orientation(path),
        "mp4" | "mov" => {
            let bytes = std::fs::read(path).map_err(|error| {
                Error::failed(format!("failed to read {}: {error}", path.display()))
            })?;
            let metadata = grana_video::read_movie_metadata(&bytes).map_err(Error::failed)?;
            Ok(metadata.orientation_for(0).map(str::to_string))
        }
        _ => Ok(None),
    }
}

fn render_report(
    arguments: &BenchRenderArgs,
    stream: &mut Stream,
    input: &mut Input,
    output_name: &str,
    reference: Option<&Path>,
    update_reference: Option<&Path>,
) -> Result<BenchReport, Error> {
    let budgets = validate_render(arguments)?;
    let filter = crate::plate::PlateFilter::new(&arguments.plate.well, arguments.plate.field)?;
    let layout = arguments.layout.map(|layout| layout.layout());
    let matrix = budgets.len() > 1;
    let total = budgets.len() * arguments.repeats;
    let scratch = Scratch::new("render")?;
    let mut report = BenchReport::new("render", arguments.input.clone(), total);
    let mut ordinal = 0usize;
    for budget in budgets {
        let budget_bytes =
            crate::resources::mib_bytes(budget, "--gpu-budget", "pass --gpu-budget 512")?;
        for index in 0..arguments.repeats {
            ordinal += 1;
            input.poll_cancel(stream);
            if input.cancelled() {
                return Err(cancelled());
            }
            stream.stage_detail(Stage::Render, format!("{} {}", ordinal, total));
            let repeat = scratch.path().join(format!("run-{ordinal}"));
            std::fs::create_dir_all(&repeat)
                .map_err(|error| Error::failed(format!("failed to prepare the render: {error}")))?;
            let output = repeat.join(output_name);
            let request = crate::render::Request {
                input: arguments.input.clone(),
                output,
                series: arguments.series.unwrap_or(0),
                series_explicit: arguments.series.is_some(),
                layout,
                filter: filter.clone(),
                group: None,
                selection: grana_image::Selection::new(),
                width: Some(arguments.width),
                height: Some(arguments.height),
                frame: arguments.frame,
                view: None,
                lineage: None,
                transparent: arguments.transparent,
                projection: arguments.projection.map(|value| value.projection()),
                convention: arguments.convention.map(|value| value.convention()),
                params: arguments.params.clone(),
                write_params: None,
                save_view: None,
                budget: budget_bytes,
                memory_budget: None,
                jobs: None,
                resume: false,
                dry_run: false,
                await_identity: true,
            };
            let started = Instant::now();
            let (rendered, metrics) =
                match crate::render::run_measured_with(&request, stream, input) {
                    Ok(crate::render::RenderRun::Rendered { path, metrics, .. }) => (path, metrics),
                    Ok(_) => return Err(Error::failed("the benchmark render returned no metrics")),
                    Err(fault) => {
                        if fault == grana_fault::Fault::Cancelled || input.cancelled() {
                            return Err(cancelled());
                        }
                        return Err(Error::failed(fault.to_string())
                            .coded(crate::recovery::fault_code(&fault))
                            .with_hint(crate::recovery::fault_hint(
                                crate::recovery::Command::Render,
                                &fault,
                            )));
                    }
                };
            let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
            let label = match (matrix, budget) {
                (true, Some(mib)) => format!("run-{}-budget-{mib}", index + 1),
                (true, None) => format!("run-{}-budget-default", index + 1),
                (false, _) => format!("run-{}", index + 1),
            };
            let mut run = BenchRun::new(label);
            run.lower("wall_ms", wall_ms, "ms");
            run.lower("open_ms", metrics.open_ms, "ms");
            run.lower("start_ms", metrics.start_ms, "ms");
            run.lower("render_ms", metrics.render_ms, "ms");
            run.lower("encode_ms", metrics.encode_ms, "ms");
            run.lower("write_ms", metrics.write_ms, "ms");
            run.lower("parallel_chunks", metrics.chunks as f64, "chunks");
            run.lower("budget_bytes", metrics.budget_bytes as f64, "bytes");
            run.lower("peak_gpu_bytes", metrics.peak_gpu_bytes as f64, "bytes");
            let decode = metrics.decode.unwrap_or_default();
            run.lower("decode_bytes", decode.decoded_bytes as f64, "bytes");
            run.lower(
                "decode_requested_bytes",
                decode.requested_bytes as f64,
                "bytes",
            );
            run.lower("decode_blocks", decode.blocks as f64, "blocks");
            run.lower(
                "decode_amplification",
                f64::from(decode.amplification),
                "ratio",
            );
            run.lower("decode_spent_ms", decode.spent_ms, "ms");
            run.lower("decode_loading_ms", decode.loading_ms, "ms");
            if let Some(profile) = metrics.passes {
                run.lower("gpu_total_ms", f64::from(profile.total()), "ms");
                for (phase, millis) in profile.sections() {
                    run.lower(&format!("gpu_{phase}_ms"), f64::from(millis), "ms");
                }
            }
            let statistics = metrics.statistics;
            let prefetched = statistics.prefetched();
            if prefetched > 0 {
                run.higher(
                    "prefetch_hit_rate",
                    statistics.prefetch_hits() as f64 / prefetched as f64,
                    "ratio",
                );
                run.higher("prefetch_hits", statistics.prefetch_hits() as f64, "hits");
            }
            let probe_total = metrics.probe_hits + metrics.probe_misses;
            let cache_hit_rate = if probe_total > 0 {
                metrics.probe_hits as f64 / probe_total as f64
            } else {
                0.0
            };
            run.higher("cache_hit_rate", cache_hit_rate, "ratio");
            run.higher("cache_hits", metrics.probe_hits as f64, "hits");
            run.lower("cache_misses", metrics.probe_misses as f64, "hits");
            run.lower("uploads", statistics.uploads() as f64, "count");
            run.lower("rewritten", statistics.rewritten() as f64, "count");
            run.lower("evictions", statistics.evictions() as f64, "count");
            run.lower("staged_bytes", statistics.staged() as f64, "bytes");
            run.lower("payload_bytes", statistics.payload() as f64, "bytes");
            let expected = arguments
                .convention
                .map(|value| value.convention())
                .unwrap_or(grana_volume::Convention::Neurological);
            if let Some(orientation) = output_orientation(&rendered)? {
                let matches = orientation.split("; ").any(|part| {
                    part.strip_prefix("convention=")
                        .is_some_and(|name| name == expected.name())
                });
                run.higher("orientation_ok", if matches { 1.0 } else { 0.0 }, "flag");
            }
            if let Some(reference) = update_reference
                && ordinal == 1
            {
                update_reference_path(&rendered, reference)?;
            }
            if let Some(reference) = reference {
                append_preview_metrics(&mut run, &rendered, reference)?;
            }
            report.push(run);
            stream.progress("bench", ordinal, total);
        }
    }
    Ok(report)
}

fn analyze(arguments: BenchAnalyzeArgs) -> Result<String, Error> {
    let mut stream = Stream::new(arguments.stream.events, arguments.stream.control);
    let mut input = Input::new(arguments.stream.control, Cancel::new());
    stream.start("bench-analyze", arguments.protocol.display());
    match analyze_report(&arguments, &mut stream, &mut input, None, None, None, None) {
        Ok(report) => {
            stream.done(false);
            finished(stream, &report, arguments.output)
        }
        Err(error) => Err(abort_error(stream, &mut input, error)),
    }
}

fn analyze_report(
    arguments: &BenchAnalyzeArgs,
    stream: &mut Stream,
    input: &mut Input,
    golden: Option<&golden::Golden>,
    reference: Option<(&Path, &str)>,
    update_golden: Option<&Path>,
    update_reference: Option<&Path>,
) -> Result<BenchReport, Error> {
    positive_repeats(arguments.repeats)?;
    if arguments.jobs.jobs == Some(0) {
        return Err(Error::invalid_hint(
            "--jobs must be a positive whole number",
            "pass --jobs 1..16",
        ));
    }
    let jobs = crate::resources::job_limit(arguments.jobs.jobs, 16, "--jobs", "pass --jobs 1..16")?;
    let protocol = Protocol::read(&arguments.protocol)?;
    let (group, selection) = crate::selection::resolve(arguments.selection.clone())?;
    let datasets = discover(&arguments.datasets, protocol.stitch())
        .map_err(|error| {
            Error::hinted(
                format!(
                    "failed to read the datasets in {}: {error}",
                    arguments.datasets.display()
                ),
                "pass an existing dataset path or a folder of datasets",
            )
            .coded(Code::Input)
        })?
        .into_iter()
        .map(|dataset| dataset.with_selection(group.clone(), selection.clone()))
        .collect::<Vec<_>>();
    if datasets.is_empty() {
        return Err(Error::invalid_hint(
            format!("{} holds no dataset", arguments.datasets.display()),
            "pass a folder of datasets or a single dataset path",
        ));
    }
    let dataset_count = datasets.len();
    let total_fields = datasets
        .iter()
        .filter(|dataset| dataset.well_key().is_some())
        .count();
    let meta = grana_image::plate_at(&arguments.datasets)
        .ok()
        .flatten()
        .map(|plate| grana_pipeline::PlateMeta {
            name: plate.name().to_string(),
            format: plate.format().to_string(),
            rows: plate.rows(),
            columns: plate.columns(),
            row_names: plate.row_names().to_vec(),
            column_names: plate.column_names().to_vec(),
        });
    let scratch = Scratch::new("analyze")?;
    let mut report = BenchReport::new(
        "analyze",
        format!(
            "{} on {}",
            arguments.protocol.display(),
            arguments.datasets.display()
        ),
        arguments.repeats,
    );
    let mut active_golden = golden.cloned();
    for index in 0..arguments.repeats {
        input.poll_cancel(stream);
        if input.cancelled() {
            return Err(cancelled());
        }
        let label = if index == 0 {
            "cold".to_string()
        } else {
            format!("warm-{}", index)
        };
        stream.stage_detail(Stage::Analyze, &label);
        let started = Instant::now();
        let running = Batch::start(Plan {
            protocol: protocol.clone(),
            datasets: datasets.clone(),
            output: scratch.path().to_path_buf(),
            jobs: jobs.unwrap_or_else(grana_pipeline::default_jobs),
            memory: None,
            project: false,
            channels: false,
            resume: index > 0,
            plate_report: grana_pipeline::PlateReportOptions {
                layout: grana_board::PlateLayout::Well,
                wells: Vec::new(),
                field: None,
                total_fields,
                meta: meta.clone(),
            },
            capture: Some(Arc::new(crate::capture::OfflineCapture::new())),
            clock: grana_pipeline::Clock::default(),
        });
        let control = running.control();
        let mut objects = 0usize;
        let mut resumed = 0usize;
        let mut failed = 0usize;
        let mut completed = 0usize;
        let mut decoded = 0u64;
        let mut requested = 0u64;
        let mut blocks = 0u64;
        let cancelled_run = loop {
            input.poll_cancel(stream);
            if input.cancelled() {
                control.cancel();
            }
            match running.poll() {
                BatchPoll::Event(event) => match event {
                    BatchEvent::Dataset { outcome, .. } => match outcome {
                        Outcome::Complete {
                            objects: count,
                            resumed: hit,
                            decode,
                            ..
                        } => {
                            objects += count;
                            completed += 1;
                            if hit {
                                resumed += 1;
                            }
                            if let Some(decode) = decode {
                                decoded += decode.decoded_bytes;
                                requested += decode.requested_bytes;
                                blocks += decode.blocks;
                            }
                            stream.progress("analyze", completed, dataset_count);
                        }
                        Outcome::Failed { .. } => failed += 1,
                    },
                    BatchEvent::Failed(_) => failed += 1,
                    BatchEvent::Done { cancelled } => break cancelled,
                    _ => {}
                },
                BatchPoll::Empty => std::thread::sleep(Duration::from_millis(10)),
                BatchPoll::Closed => {
                    return Err(Error::failed(
                        "the benchmark batch stopped before it finished".to_string(),
                    ));
                }
            }
        };
        if cancelled_run || input.cancelled() {
            return Err(cancelled());
        }
        let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
        let mut run = BenchRun::new(label);
        run.lower("wall_ms", wall_ms, "ms");
        run.lower("failed", failed as f64, "datasets");
        run.higher("completed", completed as f64, "datasets");
        run.higher("objects", objects as f64, "objects");
        run.higher(
            "cache_hit_rate",
            resumed as f64 / dataset_count as f64,
            "ratio",
        );
        run.higher("resumed", resumed as f64, "datasets");
        let amplification = if requested > 0 {
            decoded as f64 / requested as f64
        } else {
            0.0
        };
        run.lower("decode_bytes", decoded as f64, "bytes");
        run.lower("decode_requested_bytes", requested as f64, "bytes");
        run.lower("decode_blocks", blocks as f64, "blocks");
        run.lower("decode_amplification", amplification, "ratio");
        run.lower("cancelled", 0.0, "flag");
        if let Some(path) = update_golden
            && index == 0
        {
            let values = golden::collect(scratch.path()).map_err(Error::failed)?;
            let previous = if path.is_file() {
                Some(golden::Golden::read(path).map_err(Error::failed)?)
            } else {
                None
            };
            let name = previous
                .as_ref()
                .map(|held| held.name.clone())
                .or_else(|| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "golden".to_string());
            golden::Golden::write(path, &name, &values, previous.as_ref())
                .map_err(Error::failed)?;
            active_golden = Some(golden::Golden::read(path).map_err(Error::failed)?);
        }
        if let Some(golden) = active_golden.as_ref() {
            let outcome = golden::evaluate(scratch.path(), golden).map_err(Error::failed)?;
            run.higher("golden_checks", outcome.checks() as f64, "checks");
            run.lower("golden_failures", outcome.failures() as f64, "checks");
            run.lower("golden_max_error", outcome.max_error(), "ratio");
            for (name, flag) in outcome.flags() {
                run.higher(name, *flag, "flag");
            }
        }
        if let Some((reference, artifact)) = reference {
            let actual = scratch.path().join(artifact);
            if let Some(path) = update_reference
                && index == 0
            {
                update_reference_path(&actual, path)?;
            }
            append_preview_metrics(&mut run, &actual, reference)?;
        }
        report.push(run);
        if failed > 0 {
            return Err(Error::failed(format!(
                "the benchmark batch failed on {failed} dataset(s)"
            )));
        }
        stream.progress("bench", index + 1, arguments.repeats);
    }
    Ok(report)
}

fn stitch(arguments: BenchStitchArgs) -> Result<String, Error> {
    let mut stream = Stream::new(arguments.stream.events, arguments.stream.control);
    let mut input = Input::new(arguments.stream.control, Cancel::new());
    stream.start("bench-stitch", &arguments.folder);
    match stitch_report(&arguments, &mut stream, &mut input, false, None, None) {
        Ok(report) => {
            stream.done(false);
            finished(stream, &report, arguments.output)
        }
        Err(error) => Err(abort_error(stream, &mut input, error)),
    }
}

fn stitch_report(
    arguments: &BenchStitchArgs,
    stream: &mut Stream,
    input: &mut Input,
    scene_output: bool,
    reference: Option<&Path>,
    update_reference: Option<&Path>,
) -> Result<BenchReport, Error> {
    positive_repeats(arguments.repeats)?;
    let (rows, columns) = grid_size(&arguments.grid).ok_or_else(|| {
        Error::invalid_hint(
            "the grid must look like <rows>x<cols>",
            "pass the grid as rowsxcols, for example 2x3",
        )
    })?;
    let folder = if grana_image::is_remote(&arguments.folder) {
        grana_stitch::folder_remote(&arguments.folder)
    } else {
        grana_stitch::folder(Path::new(&arguments.folder))
    }
    .map_err(|detail| {
        Error::hinted(
            format!("failed to read the tiles: {detail}"),
            "pass a folder of tile images or a reachable remote url",
        )
        .coded(Code::Input)
    })?;
    if rows * columns != folder.count() {
        return Err(Error::invalid_hint(
            format!(
                "the {columns} x {rows} grid does not cover {} tiles",
                folder.count()
            ),
            "match the grid to the number of tiles in the folder",
        ));
    }
    if arguments.series >= folder.series() {
        return Err(Error::invalid_hint(
            format!(
                "the tiles hold {} series and series {} was requested",
                folder.series(),
                arguments.series
            ),
            "run grana inspect on a tile to list series",
        ));
    }
    if arguments.channel >= folder.channels(arguments.series).len() {
        return Err(Error::invalid_hint(
            format!(
                "tiles hold {} channels in series {}, channel {} requested",
                folder.channels(arguments.series).len(),
                arguments.series,
                arguments.channel
            ),
            "run grana inspect on a tile to list channels",
        ));
    }
    let mut report = BenchReport::new(
        if scene_output { "scene" } else { "stitch" },
        format!("{} {}", arguments.folder, arguments.grid),
        arguments.repeats,
    );
    for index in 0..arguments.repeats {
        input.poll_cancel(stream);
        if input.cancelled() {
            return Err(cancelled());
        }
        stream.stage_detail(
            Stage::Render,
            format!("{} {}", index + 1, arguments.repeats),
        );
        let scratch = Scratch::new("stitch")?;
        let output = scratch.path().join("stitched.ome.zarr");
        let request = grana_stitch::Request {
            tiles: folder.tiles().to_vec(),
            output: output.clone(),
            rows,
            columns,
            channel: arguments.channel,
            series: arguments.series,
            scene: scene_output,
        };
        let started = Instant::now();
        let cancel = input.cancel().clone();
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
        let summary = grana_stitch::stitch(&request, &cancel, &mut progress);
        drop(progress);
        let summary = match summary {
            Ok(summary) => summary,
            Err(error) => {
                if cancel.cancelled() {
                    return Err(cancelled());
                }
                let detail = format!("the stitch failed: {error}");
                return Err(Error::hinted(
                    detail.clone(),
                    "fix tile inputs or raise --memory-budget",
                )
                .coded(crate::recovery::text_code(&detail)));
            }
        };
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(cancelled());
        }
        let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
        let mut run = BenchRun::new(format!("run-{}", index + 1));
        run.lower("wall_ms", wall_ms, "ms");
        run.lower("output_bytes", summary.bytes() as f64, "bytes");
        let decoded = summary.decoded_bytes();
        let requested = summary.decode_requested_bytes();
        let amplification = if requested > 0 {
            decoded as f64 / requested as f64
        } else {
            0.0
        };
        run.lower("decode_bytes", decoded as f64, "bytes");
        run.lower("decode_requested_bytes", requested as f64, "bytes");
        run.lower("decode_amplification", amplification, "ratio");
        let plane_total = summary.plane_hits() + summary.plane_built();
        let reuse = if plane_total > 0 {
            summary.plane_hits() as f64 / plane_total as f64
        } else {
            0.0
        };
        run.higher("cache_hit_rate", reuse, "ratio");
        run.higher("plane_reuse_rate", reuse, "ratio");
        run.higher("plane_hits", summary.plane_hits() as f64, "hits");
        run.lower("plane_built", summary.plane_built() as f64, "planes");
        run.higher("tiles", summary.offsets().len() as f64, "tiles");
        if scene_output {
            let validation = grana_format::zarr::validate_store(&output).map_err(|error| {
                Error::hinted(
                    error.to_string(),
                    "fix the scene output or rerun the stitch benchmark",
                )
                .coded(Code::Input)
            })?;
            let scene = validation.scene().ok_or_else(|| {
                Error::failed("the scene output reports no scene graph").coded(Code::Failed)
            })?;
            let members = scene.members().len();
            let connected = scene
                .members()
                .iter()
                .filter(|member| member.connected())
                .count();
            run.higher("scene_valid", 1.0, "flag");
            run.higher("scene_members", members as f64, "members");
            run.higher(
                "scene_transforms",
                scene.transforms().len() as f64,
                "transforms",
            );
            run.higher(
                "scene_connected",
                if members == 0 {
                    0.0
                } else {
                    connected as f64 / members as f64
                },
                "ratio",
            );
            let preview_path = scratch.path().join("scene-preview.png");
            let render = crate::render::Request {
                input: output.display().to_string(),
                output: preview_path.clone(),
                series: 0,
                series_explicit: true,
                layout: None,
                filter: crate::plate::PlateFilter::default(),
                group: None,
                selection: grana_image::Selection::new(),
                width: Some(128),
                height: Some(128),
                frame: Some(0),
                view: None,
                lineage: None,
                transparent: false,
                projection: None,
                convention: None,
                params: None,
                write_params: None,
                save_view: None,
                budget: None,
                memory_budget: None,
                jobs: None,
                resume: false,
                dry_run: false,
                await_identity: true,
            };
            match crate::render::run_measured_with(&render, stream, input) {
                Ok(crate::render::RenderRun::Rendered { path: rendered, .. }) => {
                    if let Some(target) = update_reference
                        && index == 0
                    {
                        update_reference_path(&rendered, target)?;
                    }
                    if let Some(reference) = reference {
                        append_preview_metrics(&mut run, &rendered, reference)?;
                    }
                }
                Ok(_) => {
                    return Err(Error::failed("the scene preview render returned no output")
                        .coded(Code::Output));
                }
                Err(fault) => {
                    return Err(Error::failed(fault.to_string())
                        .coded(crate::recovery::fault_code(&fault))
                        .with_hint(crate::recovery::fault_hint(
                            crate::recovery::Command::Render,
                            &fault,
                        )));
                }
            }
        }
        report.push(run);
        stream.progress("bench", index + 1, arguments.repeats);
    }
    Ok(report)
}

fn resolve_text(base: &Path, value: &str) -> String {
    if grana_image::is_remote(value) || value.starts_with("git+") {
        return value.to_string();
    }
    let path = Path::new(value);
    if path.is_absolute() {
        value.to_string()
    } else {
        base.join(path).display().to_string()
    }
}

fn resolve_local(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn render_scenario(
    scenario: &RenderScenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
    update_golden: bool,
) -> Result<BenchReport, Error> {
    let mut budgets = Vec::new();
    if let Some(budget) = scenario.budget {
        budgets.push(budget);
    }
    budgets.extend(scenario.budgets.iter().copied());
    let resolved = resolve_text(base, &scenario.input);
    let mut server = None;
    let served = match scenario.transport {
        Transport::Direct => resolved,
        Transport::Http => {
            if grana_image::is_remote(&resolved) {
                return Err(Error::invalid_hint(
                    format!(
                        "the scenario {} uses transport http with the remote input {resolved}",
                        scenario.name
                    ),
                    "use transport http with a local dataset, or transport direct for a remote url",
                ));
            }
            let server_instance =
                grana_bench::LocalServer::serve(Path::new(&resolved)).map_err(Error::failed)?;
            let url = server_instance.url();
            server = Some(server_instance);
            url
        }
    };
    let arguments = BenchRenderArgs {
        input: served,
        layout: scenario.layout.map(|layout| match layout {
            PlateLayout::Well => PlateLayoutArg::Well,
            PlateLayout::Field => PlateLayoutArg::Field,
        }),
        plate: crate::command::PlateFilterArgs {
            well: scenario.well.clone(),
            field: scenario.field,
        },
        width: scenario.width.unwrap_or(512),
        height: scenario.height.unwrap_or(512),
        series: scenario.series,
        frame: scenario.frame,
        transparent: scenario.transparent,
        projection: scenario.projection.map(|projection| match projection {
            SuiteProjection::Maximum => ProjectionArg::Maximum,
            SuiteProjection::Blend => ProjectionArg::Blend,
            SuiteProjection::Shading => ProjectionArg::Shading,
        }),
        convention: scenario.convention.map(|convention| match convention {
            SuiteConvention::Neurological => ConventionArg::Neurological,
            SuiteConvention::Radiological => ConventionArg::Radiological,
        }),
        params: scenario
            .params
            .as_ref()
            .map(|path| resolve_local(base, path)),
        repeats: scenario.repeats,
        gpu_budget: budgets,
        stream: StreamArgs::default(),
        output: None,
    };
    let reference = scenario
        .reference
        .as_ref()
        .map(|path| resolve_local(base, path));
    let output = scenario.output.as_deref().unwrap_or("render.png");
    let mut report = render_report(
        &arguments,
        stream,
        input,
        output,
        reference.as_deref(),
        if update_golden {
            reference.as_deref()
        } else {
            None
        },
    )?;
    if scenario.layout.is_some() {
        report.kind = "plate".to_string();
    }
    if let Some(server) = &server {
        let requests = server.requests() as f64;
        for run in &mut report.runs {
            run.higher("remote_requests", requests, "requests");
        }
    }
    Ok(report)
}

fn analyze_scenario(
    scenario: &AnalyzeScenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
    update_golden: bool,
) -> Result<BenchReport, Error> {
    let datasets = resolve_text(base, &scenario.datasets);
    let arguments = BenchAnalyzeArgs {
        protocol: resolve_local(base, &scenario.protocol),
        datasets: PathBuf::from(datasets),
        jobs: JobArgs {
            jobs: scenario.jobs,
        },
        repeats: scenario.repeats,
        stream: StreamArgs::default(),
        output: None,
        selection: crate::command::SelectionArgs {
            group: scenario.group.clone(),
            select: scenario.select.clone(),
        },
    };
    let golden_path = scenario
        .golden
        .as_ref()
        .map(|path| resolve_local(base, path));
    let golden = if update_golden {
        None
    } else {
        golden_path
            .as_deref()
            .map(golden::Golden::read)
            .transpose()
            .map_err(|detail| {
                Error::invalid_hint(
                    detail,
                    "fix the golden file; expected format = 1 with unique [[metric]] entries",
                )
            })?
    };
    let reference = scenario.reference.as_ref().map(|path| {
        (
            resolve_local(base, path),
            scenario.artifact.clone().unwrap_or_default(),
        )
    });
    let mut report = analyze_report(
        &arguments,
        stream,
        input,
        golden.as_ref(),
        reference
            .as_ref()
            .map(|(path, artifact)| (path.as_path(), artifact.as_str())),
        if update_golden {
            golden_path.as_deref()
        } else {
            None
        },
        if update_golden {
            reference.as_ref().map(|(path, _)| path.as_path())
        } else {
            None
        },
    )?;
    if scenario.reference.is_some() {
        report.kind = "figure".to_string();
    }
    Ok(report)
}

fn stitch_scenario(
    scenario: &StitchScenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
    update_golden: bool,
) -> Result<BenchReport, Error> {
    let arguments = BenchStitchArgs {
        folder: resolve_text(base, &scenario.folder),
        grid: scenario.grid.clone(),
        channel: scenario.channel,
        series: scenario.series,
        repeats: scenario.repeats,
        stream: StreamArgs::default(),
        output: None,
    };
    let reference = scenario
        .reference
        .as_ref()
        .map(|path| resolve_local(base, path));
    stitch_report(
        &arguments,
        stream,
        input,
        scenario.scene,
        reference.as_deref(),
        if update_golden {
            reference.as_deref()
        } else {
            None
        },
    )
}

fn cache_scenario(
    scenario: &CacheScenario,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchReport, Error> {
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(cancelled());
    }
    grana_bench::run_cache(scenario).map_err(Error::failed)
}

fn local_input(base: &Path, value: &str, scenario: &str) -> Result<PathBuf, Error> {
    if grana_image::is_remote(value) {
        return Err(Error::invalid_hint(
            format!("the scenario {scenario} needs a local dataset path, not {value}"),
            "point the scenario input at a local dataset folder",
        ));
    }
    Ok(resolve_local(base, Path::new(value)))
}

fn http_cache_scenario(
    scenario: &HttpCacheScenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchReport, Error> {
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(cancelled());
    }
    let path = local_input(base, &scenario.input, &scenario.name)?;
    let executable = std::env::current_exe().ok();
    grana_bench::run_http_cache(scenario, &path, executable.as_deref()).map_err(Error::failed)
}

struct S3ConfigGuard {
    previous: grana_net::s3::Config,
}

impl Drop for S3ConfigGuard {
    fn drop(&mut self) {
        grana_net::s3::install(self.previous.clone());
    }
}

fn largest_file(root: &Path) -> Result<Option<(String, u64)>, String> {
    fn walk(base: &Path, folder: &Path, best: &mut Option<(String, u64)>) -> Result<(), String> {
        let entries = std::fs::read_dir(folder)
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = entry.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                walk(base, &path, best)?;
            } else if metadata.is_file()
                && metadata.len() >= 4
                && metadata.len() <= 4 << 20
                && best.as_ref().is_none_or(|(_, size)| metadata.len() > *size)
            {
                let relative = path
                    .strip_prefix(base)
                    .map_err(|error| error.to_string())?
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                *best = Some((relative, metadata.len()));
            }
        }
        Ok(())
    }
    let mut best = None;
    walk(root, root, &mut best)?;
    Ok(best)
}

fn s3_repeat(
    scenario: &S3Scenario,
    root: &Path,
    bucket: &str,
    prefix: &str,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchRun, Error> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| Error::failed(error.to_string()))?
        .as_nanos();
    let scratch =
        std::env::temp_dir().join(format!("grana-bench-s3-{}-{nanos}", std::process::id()));
    let cache_root = scratch.join("grana").join("http-cache");
    std::fs::create_dir_all(&cache_root)
        .map_err(|error| Error::failed(format!("failed to prepare the s3 cache: {error}")))?;
    let config = grana_net::s3::Config {
        endpoint: "http://127.0.0.1".to_string(),
        region: "us-east-1".to_string(),
        access_key: "grana-bench".to_string(),
        secret_key: "grana-bench-secret".to_string(),
        session_token: None,
    };
    let server = grana_bench::LocalS3::serve(root, bucket, prefix, scenario.page_size, &config)
        .map_err(Error::failed)?;
    let config = grana_net::s3::Config {
        endpoint: server.endpoint(),
        ..config
    };
    let previous = grana_net::s3::configured();
    let _guard = S3ConfigGuard {
        previous: previous.clone(),
    };
    grana_net::s3::install(grana_net::s3::Config::default());
    let missing_ok =
        grana_net::Client::with_cache(Some(cache_root.clone()), grana_net::CacheLimits::default())
            .probe(&format!("s3://{bucket}/{prefix}/.zattrs"))
            .err()
            .is_some_and(|error| error.to_string().contains("grana config s3 set"));
    grana_net::s3::install(config.clone());
    let client =
        grana_net::Client::with_cache(Some(cache_root.clone()), grana_net::CacheLimits::default());
    let dataset_url = format!("s3://{bucket}/{prefix}");
    let started = Instant::now();
    let mut errors = 0u64;
    let mut list_ok = 0u64;
    let mut range_ok = 0u64;
    let children = client
        .list_children(&dataset_url)
        .map_err(|error| Error::failed(error.to_string()))?;
    let mut expected = Vec::new();
    let entries = std::fs::read_dir(root)
        .map_err(|error| Error::failed(format!("failed to read {}: {error}", root.display())))?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::failed(error.to_string()))?;
        expected.push(entry.file_name().to_string_lossy().into_owned());
    }
    expected.sort();
    if children == expected {
        list_ok = 1;
    } else {
        errors += 1;
    }
    if let Some((relative, size)) = largest_file(root).map_err(Error::failed)? {
        let url = format!("{dataset_url}/{relative}");
        let end = size.min(1024) - 1;
        let fetched = client
            .get(&url, Some(grana_net::Span::Between(0, end)))
            .map_err(|error| Error::failed(error.to_string()))?
            .ok_or_else(|| Error::failed(format!("the s3 object {url} vanished")))?;
        let expected_bytes = std::fs::read(root.join(&relative))
            .map_err(|error| Error::failed(error.to_string()))?;
        let end = end as usize;
        if fetched.bytes == expected_bytes[..=end] {
            range_ok = 1;
        } else {
            errors += 1;
        }
    }
    let arguments = BenchRenderArgs {
        input: dataset_url,
        layout: None,
        plate: crate::command::PlateFilterArgs::default(),
        width: scenario.width.unwrap_or(128),
        height: scenario.height.unwrap_or(128),
        series: None,
        frame: scenario.frame.or(Some(0)),
        transparent: false,
        projection: None,
        convention: None,
        params: None,
        repeats: 1,
        gpu_budget: Vec::new(),
        stream: StreamArgs::default(),
        output: None,
    };
    let render_ok = match render_report(&arguments, stream, input, "render.png", None, None) {
        Ok(_) => 1u64,
        Err(error) => return Err(error),
    };
    let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
    let _ = std::fs::remove_dir_all(&scratch);
    let mut run = BenchRun::new("run-1");
    run.lower("wall_ms", wall_ms, "ms");
    run.higher("signatures", server.signatures() as f64, "checks");
    run.lower(
        "signature_failures",
        server.signature_failures() as f64,
        "count",
    );
    run.higher("list_pages", server.list_pages() as f64, "pages");
    run.higher("list_ok", list_ok as f64, "flag");
    run.higher("range_requests", server.range_requests() as f64, "requests");
    run.higher("range_ok", range_ok as f64, "flag");
    run.higher("render_ok", render_ok as f64, "flag");
    run.higher(
        "missing_credentials_ok",
        if missing_ok { 1.0 } else { 0.0 },
        "flag",
    );
    run.lower("errors", errors as f64, "count");
    run.higher("remote_requests", server.requests() as f64, "requests");
    Ok(run)
}

fn s3_scenario(
    scenario: &S3Scenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchReport, Error> {
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(cancelled());
    }
    let root = local_input(base, &scenario.input, &scenario.name)?;
    if !root.is_dir() {
        return Err(Error::invalid_hint(
            format!(
                "the s3 scenario {} needs a local dataset folder, not {}",
                scenario.name,
                root.display()
            ),
            "point the scenario input at a local dataset folder",
        ));
    }
    let bucket = scenario
        .bucket
        .clone()
        .unwrap_or_else(|| "grana".to_string());
    let prefix = "dataset";
    let mut report = BenchReport::new("s3", format!("s3://{bucket}/{prefix}"), scenario.repeats);
    for repeat in 0..scenario.repeats {
        input.poll_cancel(stream);
        if input.cancelled() {
            return Err(cancelled());
        }
        let mut run = s3_repeat(scenario, &root, &bucket, prefix, stream, input)?;
        run.label = format!("run-{}", repeat + 1);
        report.push(run);
    }
    Ok(report)
}

fn suite(arguments: BenchSuiteArgs) -> Result<String, Error> {
    let suite = Suite::read(&arguments.manifest).map_err(|detail| {
        Error::hinted(
            detail,
            "fix the suite manifest; each [[scenario]] needs name, kind and its fields",
        )
        .coded(Code::Input)
    })?;
    let thresholds = arguments
        .thresholds
        .as_ref()
        .map(|path| Thresholds::read(path))
        .transpose()
        .map_err(|detail| {
            Error::hinted(
                detail,
                "fix the thresholds toml; each [[check]] names kind and metric",
            )
            .coded(Code::Input)
        })?;
    let base = arguments
        .manifest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    if arguments.update_golden
        && let Some(scenario) = suite.scenarios.iter().find(|scenario| {
            scenario_updatable(scenario) && scenario_baseline(scenario, &base).is_none()
        })
    {
        return Err(Error::invalid_hint(
            format!(
                "the scenario {} names no golden baseline or reference image to update",
                scenario.name()
            ),
            "add golden or reference to every updatable suite scenario before --update-golden",
        ));
    }
    let name = suite.name.clone().unwrap_or_else(|| {
        arguments
            .manifest
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("suite")
            .to_string()
    });
    let mut stream = Stream::new(arguments.stream.events, arguments.stream.control);
    let mut input = Input::new(arguments.stream.control, Cancel::new());
    stream.start("bench-suite", arguments.manifest.display());
    let total = suite.scenarios.len();
    let mut report = SuiteReport::new(name);
    let mut updated = Vec::new();
    for (index, scenario) in suite.scenarios.iter().enumerate() {
        input.poll_cancel(&mut stream);
        if input.cancelled() {
            return Err(abort_error(stream, &mut input, cancelled()));
        }
        stream.emit(
            Event::new("step")
                .field("stage", "scenario")
                .field("index", index + 1)
                .field("total", total)
                .field("name", scenario.name()),
        );
        let cache = Scratch::new("suite-cache")?;
        let _cache_env = CacheEnv::isolate(cache.path());
        let outcome = match scenario {
            Scenario::Render(render) => render_scenario(
                render,
                &base,
                &mut stream,
                &mut input,
                arguments.update_golden,
            ),
            Scenario::Analyze(analyze) => analyze_scenario(
                analyze,
                &base,
                &mut stream,
                &mut input,
                arguments.update_golden,
            ),
            Scenario::Stitch(stitch) => stitch_scenario(
                stitch,
                &base,
                &mut stream,
                &mut input,
                arguments.update_golden,
            ),
            Scenario::Deconvolve(deconvolve) => {
                deconvolve_scenario(deconvolve, &base, &mut stream, &mut input)
            }
            Scenario::Cache(cache) => cache_scenario(cache, &mut stream, &mut input),
            Scenario::HttpCache(cache) => {
                http_cache_scenario(cache, &base, &mut stream, &mut input)
            }
            Scenario::S3(s3) => s3_scenario(s3, &base, &mut stream, &mut input),
        };
        let scenario_report = match outcome {
            Ok(report) => report,
            Err(error) => return Err(abort_error(stream, &mut input, error)),
        };
        report.push(scenario.name(), scenario_report);
        if arguments.update_golden
            && let Some(path) = scenario_baseline(scenario, &base)
        {
            updated.push(path);
        }
        stream.progress("suite", index + 1, total);
    }
    let mut text = report
        .to_toml()
        .map_err(|detail| Error::failed(detail).coded(Code::Failed))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(path) = &arguments.output {
        write_text(&text, path)?;
    }
    for path in &updated {
        eprintln!("note updated {}", path.display());
    }
    let mut failure = None;
    let output = if let Some(thresholds) = &thresholds {
        let outcome = match grana_bench::check_suite(&report, thresholds) {
            Ok(outcome) => outcome,
            Err(detail) => {
                return Err(abort_error(
                    stream,
                    &mut input,
                    Error::hinted(detail, "fix the thresholds toml or suite reports")
                        .coded(Code::Input),
                ));
            }
        };
        if !outcome.ok() {
            failure = Some(format!("{} threshold violations", outcome.failed()));
        }
        render_suite_check(&arguments.manifest, arguments.output.as_deref(), &outcome)
    } else {
        match &arguments.output {
            Some(path) => format!("{}\n", path.display()),
            None => text,
        }
    };
    if let Some(detail) = failure {
        stream.failed(&detail);
        if stream.streaming() {
            stream.line(output);
            return Err(Error::failed(detail).coded(Code::Check));
        }
        return Err(Error::failed_with(detail, output)
            .coded(Code::Check)
            .with_hint(Some(
                "adjust the scenario or thresholds, then rerun grana bench check",
            )));
    }
    stream.done(false);
    if stream.streaming() {
        stream.line(output);
        Ok(stream.finish())
    } else {
        Ok(output)
    }
}

fn compare(arguments: BenchCompareArgs) -> Result<String, Error> {
    if !arguments.tolerance.is_finite() || arguments.tolerance < 0.0 {
        return Err(Error::invalid_hint(
            "--tolerance is a non-negative fraction such as 0.1",
            "pass --tolerance 0.1",
        ));
    }
    let store = grana_bench::BaselineStore::default_store()
        .map_err(|detail| Error::failed(detail).coded(Code::Input))?;
    let candidate = BenchReport::read(&arguments.candidate).map_err(|detail| {
        Error::hinted(detail, "pass an existing benchmark report toml").coded(Code::Input)
    })?;
    let baseline = match &arguments.baseline {
        Some(path) => BenchReport::read(path).map_err(|detail| {
            Error::hinted(detail, "pass an existing baseline report toml").coded(Code::Input)
        })?,
        None => store
            .load(&candidate.machine, &candidate.kind)
            .map_err(|detail| Error::failed(detail).coded(Code::Input))?
            .ok_or_else(|| {
                Error::hinted(
                    format!(
                        "no stored {} baseline for {}",
                        candidate.kind, candidate.machine
                    ),
                    "pass --baseline <report.toml> or run grana bench baseline save <report.toml>",
                )
                .coded(Code::Input)
            })?,
    };
    let outcome =
        grana_bench::compare(&baseline, &candidate, arguments.tolerance).map_err(|detail| {
            Error::hinted(
                detail,
                "pass matching baseline and candidate reports of one benchmark kind",
            )
            .coded(Code::Input)
        })?;
    let saved = if outcome.ok() && arguments.update {
        Some(store.save(&candidate).map_err(|detail| {
            Error::hinted(detail, "check the baseline directory permissions").coded(Code::Output)
        })?)
    } else {
        None
    };
    let output = render_compare(&arguments.candidate, &outcome, saved.as_deref());
    if outcome.ok() {
        Ok(output)
    } else {
        Err(Error::failed_with(
            format!("{} benchmark regressions", outcome.failed()),
            output,
        )
        .coded(Code::Check)
        .with_hint(Some(
            "inspect the regression rows, then rerun grana bench compare",
        )))
    }
}

fn baseline(command: BenchBaselineCommand) -> Result<String, Error> {
    let store = grana_bench::BaselineStore::default_store()
        .map_err(|detail| Error::failed(detail).coded(Code::Input))?;
    match command {
        BenchBaselineCommand::Save { report } => {
            let report = BenchReport::read(&report).map_err(|detail| {
                Error::hinted(detail, "pass an existing benchmark report toml").coded(Code::Input)
            })?;
            let path = store.save(&report).map_err(|detail| {
                Error::hinted(detail, "check the baseline directory permissions")
                    .coded(Code::Output)
            })?;
            Ok(format!("{}\n", path.display()))
        }
        BenchBaselineCommand::List => {
            let machine = grana_bench::machine_class();
            let entries = store
                .list(&machine)
                .map_err(|detail| Error::failed(detail).coded(Code::Input))?;
            let mut table = Table::new(&["kind", "target", "path"]);
            for entry in entries {
                table.push([entry.kind, entry.target, entry.path.display().to_string()]);
            }
            Ok(table.render())
        }
    }
}

fn percent(value: f64) -> String {
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "+inf%".to_string()
        } else {
            "-inf%".to_string()
        };
    }
    format!("{:+.2}%", value * 100.0)
}

fn limit_text(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!("[{min}, {max}]"),
        (Some(min), None) => format!(">= {min}"),
        (None, Some(max)) => format!("<= {max}"),
        (None, None) => unreachable!("a threshold bounds at least one side"),
    }
}

fn render_check(subject: &Path, outcome: &CheckOutcome) -> String {
    let state = match outcome.ok() {
        true => "ok",
        false => "failed",
    };
    let mut output = format!("{state} check {}\n", subject.display());
    for skipped in &outcome.skipped {
        output.push_str(&format!("  skip {} {}\n", skipped.run, skipped.metric));
    }
    if !outcome.violations.is_empty() {
        let mut table = Table::new(&["run", "metric", "value", "limit"]);
        for violation in &outcome.violations {
            table.push([
                violation.run.clone(),
                violation.metric.clone(),
                format!("{:.4}", violation.value),
                limit_text(violation.min, violation.max),
            ]);
        }
        output.push_str(&table.render_indented("  "));
    }
    output.push_str(&format!(
        "  checked {}, failed {}\n",
        outcome.checked,
        outcome.failed()
    ));
    output
}

fn render_suite_check(
    manifest: &Path,
    report: Option<&Path>,
    outcome: &SuiteCheckOutcome,
) -> String {
    let state = match outcome.ok() {
        true => "ok",
        false => "failed",
    };
    let mut output = format!("{state} suite {}\n", manifest.display());
    if let Some(report) = report {
        output.push_str(&format!("  report {}\n", report.display()));
    }
    let mut table = Table::new(&["scenario", "run", "metric", "value", "limit"]);
    for scenario in &outcome.scenarios {
        for skipped in &scenario.outcome.skipped {
            output.push_str(&format!(
                "  skip {} {} {}\n",
                scenario.scenario, skipped.run, skipped.metric
            ));
        }
        for violation in &scenario.outcome.violations {
            table.push([
                scenario.scenario.clone(),
                violation.run.clone(),
                violation.metric.clone(),
                format!("{:.4}", violation.value),
                limit_text(violation.min, violation.max),
            ]);
        }
    }
    if !table.is_empty() {
        output.push_str(&table.render_indented("  "));
    }
    output.push_str(&format!(
        "  scenarios {}, checked {}, failed {}\n",
        outcome.scenarios.len(),
        outcome.checked(),
        outcome.failed()
    ));
    output
}

fn render_checked(subject: &Path, checked: &CheckedReport) -> String {
    match checked {
        CheckedReport::Single(outcome) => render_check(subject, outcome),
        CheckedReport::Suite(outcome) => render_suite_check(subject, None, outcome),
    }
}

fn checked_failed(checked: &CheckedReport) -> usize {
    match checked {
        CheckedReport::Single(outcome) => outcome.failed(),
        CheckedReport::Suite(outcome) => outcome.failed(),
    }
}

fn render_compare(candidate: &Path, outcome: &CompareOutcome, saved: Option<&Path>) -> String {
    let state = match outcome.ok() {
        true => "ok",
        false => "failed",
    };
    let mut output = format!("{state} compare {}\n", candidate.display());
    if !outcome.added.is_empty() {
        output.push_str("  new metrics\n");
        let mut table = Table::new(&["run", "metric", "value"]);
        for metric in &outcome.added {
            table.push([
                metric.run.clone(),
                metric.metric.clone(),
                format!("{:.4}", metric.value),
            ]);
        }
        output.push_str(&table.render_indented("    "));
    }
    if !outcome.regressions.is_empty() {
        let mut table = Table::new(&["run", "metric", "change", "baseline", "candidate"]);
        for regression in &outcome.regressions {
            table.push([
                regression.run.clone(),
                regression.metric.clone(),
                percent(regression.delta),
                format!("{:.4}", regression.baseline),
                format!("{:.4}", regression.candidate),
            ]);
        }
        output.push_str(&table.render_indented("  "));
    }
    if let Some(path) = saved {
        output.push_str(&format!("  baseline {}\n", path.display()));
    }
    match outcome.ok() {
        true => output.push_str(&format!(
            "  compared {}, tolerance {:.2}%\n",
            outcome.compared,
            outcome.tolerance * 100.0
        )),
        false => output.push_str(&format!(
            "  compared {}, regressed {}, tolerance {:.2}%\n",
            outcome.compared,
            outcome.failed(),
            outcome.tolerance * 100.0
        )),
    }
    output
}

fn check(arguments: BenchCheckArgs) -> Result<String, Error> {
    let text = std::fs::read_to_string(&arguments.report).map_err(|error| {
        Error::hinted(
            format!("failed to read {}: {error}", arguments.report.display()),
            "pass an existing benchmark report toml",
        )
        .coded(Code::Input)
    })?;
    let thresholds = Thresholds::read(&arguments.thresholds).map_err(|detail| {
        Error::hinted(
            detail,
            "fix the thresholds toml; each [[check]] names kind and metric",
        )
        .coded(Code::Input)
    })?;
    let checked = grana_bench::check_text(&text, &thresholds).map_err(|detail| {
        Error::hinted(
            format!("{}: {detail}", arguments.report.display()),
            "make the thresholds cover the report kind and metrics",
        )
        .coded(Code::Input)
    })?;
    let output = render_checked(&arguments.report, &checked);
    if checked_failed(&checked) == 0 {
        Ok(output)
    } else {
        Err(Error::failed_with(
            format!("{} threshold violations", checked_failed(&checked)),
            output,
        )
        .coded(Code::Check)
        .with_hint(Some(
            "adjust the benchmark or thresholds, then rerun grana bench check",
        )))
    }
}

fn scenario_baseline(scenario: &Scenario, base: &Path) -> Option<PathBuf> {
    match scenario {
        Scenario::Render(render) => render
            .reference
            .as_deref()
            .map(|path| resolve_local(base, path)),
        Scenario::Analyze(analyze) => analyze
            .golden
            .as_deref()
            .or(analyze.reference.as_deref())
            .map(|path| resolve_local(base, path)),
        Scenario::Stitch(stitch) => stitch
            .reference
            .as_deref()
            .map(|path| resolve_local(base, path)),
        Scenario::Deconvolve(_) | Scenario::Cache(_) | Scenario::HttpCache(_) | Scenario::S3(_) => {
            None
        }
    }
}

fn scenario_updatable(scenario: &Scenario) -> bool {
    matches!(
        scenario,
        Scenario::Render(_) | Scenario::Analyze(_) | Scenario::Stitch(_)
    )
}

fn deconvolve_scenario(
    scenario: &DeconvolveScenario,
    base: &Path,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchReport, Error> {
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(cancelled());
    }
    let scratch = Scratch::new("deconvolve")?;
    let xml = resolve_local(base, Path::new(&scenario.xml));
    let output = scratch.path().join(if scenario.scene {
        "scene.ome.zarr"
    } else {
        "restored.ome.zarr"
    });
    let executable = std::env::current_exe().map_err(|error| {
        Error::failed(format!("failed to locate the grana executable: {error}"))
    })?;
    let mut command = Command::new(executable);
    command
        .arg("deconvolve")
        .arg(&xml)
        .arg(&output)
        .arg("--events");
    for value in &scenario.channel {
        command.arg("--channel").arg(value);
    }
    for value in &scenario.psf {
        command.arg("--psf").arg(value);
    }
    for value in &scenario.na {
        command.arg("--na").arg(value);
    }
    for value in &scenario.wavelength {
        command.arg("--wavelength").arg(value);
    }
    for value in &scenario.immersion {
        command.arg("--immersion").arg(value);
    }
    for value in &scenario.sample {
        command.arg("--sample").arg(value);
    }
    for value in &scenario.depth {
        command.arg("--depth").arg(value);
    }
    command
        .arg("--iterations")
        .arg(scenario.iterations.to_string())
        .arg("--tikhonov")
        .arg(scenario.tikhonov.to_string());
    if let Some(budget) = scenario.gpu_budget {
        command.arg("--gpu-budget").arg(budget.to_string());
    }
    if let Some(budget) = scenario.memory_budget {
        command.arg("--memory-budget").arg(budget.to_string());
    }
    if let Some(jobs) = scenario.jobs {
        command.arg("--jobs").arg(jobs.to_string());
    }
    if scenario.scene {
        command.arg("--scene");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let started = Instant::now();
    let completed = command
        .output()
        .map_err(|error| Error::failed(format!("failed to run deconvolve: {error}")))?;
    let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
    if !completed.status.success() {
        let detail = String::from_utf8_lossy(&completed.stderr);
        let stdout = String::from_utf8_lossy(&completed.stdout);
        return Err(Error::failed(format!(
            "the deconvolve scenario {} failed: {} {}",
            scenario.name,
            detail.trim(),
            stdout
                .lines()
                .filter(|line| line.starts_with("error "))
                .collect::<Vec<_>>()
                .join(" ")
        )));
    }
    let stdout = String::from_utf8_lossy(&completed.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    let optics: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("event optics "))
        .collect();
    let chunk_lines: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("event chunk "))
        .collect();
    let chunks = chunk_lines.len();
    let budget_fields = chunk_lines.iter().all(|line| line.contains("budget="));
    let budget_shrinks = lines
        .iter()
        .filter(|line| line.starts_with("event budget ") && line.contains("action=shrink"))
        .count();
    let failed_events = lines
        .iter()
        .filter(|line| line.starts_with("event failed "))
        .count();
    let missing = scenario
        .expect_optics
        .iter()
        .filter(|expected| !optics.iter().any(|line| line.contains(expected.as_str())))
        .collect::<Vec<_>>();
    let optics_ok = missing.is_empty() && !optics.is_empty();
    let budget_ok = chunks > 0
        && budget_fields
        && budget_shrinks >= scenario.expect_budget_shrinks
        && failed_events == 0;
    let mut run = BenchRun::new("run-1");
    run.lower("wall_ms", wall_ms, "ms");
    run.higher("event_optics", optics.len() as f64, "events");
    run.higher("event_chunks", chunks as f64, "events");
    run.higher("event_budget_shrinks", budget_shrinks as f64, "events");
    run.higher("optics_ok", if optics_ok { 1.0 } else { 0.0 }, "flag");
    run.higher("budget_ok", if budget_ok { 1.0 } else { 0.0 }, "flag");
    if let Some(reference) = scenario.reference.as_deref() {
        let reference = resolve_local(base, reference);
        let scores = grana_quality::volume::compare_files(
            &output,
            scenario.output_channel,
            &reference,
            scenario.reference_channel,
        )
        .map_err(Error::failed)?;
        run.higher("volume_psnr_db", scores.psnr_db(), "db");
        run.higher("volume_correlation", scores.correlation(), "ratio");
        run.lower("volume_mae", scores.mae(), "value");
        run.lower("volume_rmse", scores.rmse(), "value");
        run.lower("volume_nrmse", scores.nrmse(), "ratio");
    }
    if scenario.scene {
        let validation = grana_format::zarr::validate_store(&output)
            .map_err(|error| Error::failed(error.to_string()))?;
        let scene = validation
            .scene()
            .ok_or_else(|| Error::failed("the deconvolve scene reports no scene graph"))?;
        let members = scene.members().len();
        let connected = scene
            .members()
            .iter()
            .filter(|member| member.connected())
            .count();
        run.higher("scene_valid", 1.0, "flag");
        run.higher("scene_members", members as f64, "members");
        run.higher(
            "scene_connected",
            if members == 0 {
                0.0
            } else {
                connected as f64 / members as f64
            },
            "ratio",
        );
    }
    let mut report = BenchReport::new("deconvolve", xml.display().to_string(), 1);
    report.push(run);
    Ok(report)
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
