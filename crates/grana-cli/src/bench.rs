use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use grana_bench::{
    AnalyzeScenario, BenchReport, BenchRun, CacheScenario, Convention as SuiteConvention,
    HttpCacheScenario, Projection as SuiteProjection, RenderScenario, S3Scenario, Scenario,
    StitchScenario, Suite, SuiteReport, Thresholds, Transport,
};
use grana_event::{Control as Input, Stage, Stream};
use grana_pipeline::{Batch, BatchEvent, BatchPoll, Outcome, Plan, discover};
use grana_protocol::Protocol;
use grana_quality::{golden, image};
use grana_sync::Cancel;

use crate::Error;
use crate::command::{
    BenchAnalyzeArgs, BenchBaselineCommand, BenchCheckArgs, BenchCommand, BenchCompareArgs,
    BenchRenderArgs, BenchStitchArgs, BenchSuiteArgs, ConventionArg, ProjectionArg,
};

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
            Error::failed(format!("failed to create {}: {error}", parent.display()))
        })?;
    }
    std::fs::write(path, text)
        .map_err(|error| Error::failed(format!("failed to write {}: {error}", path.display())))
}

fn emit(report: &BenchReport, output: Option<PathBuf>) -> Result<String, Error> {
    let mut text = report.to_toml().map_err(Error::failed)?;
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
    if arguments.budgets.contains(&0) {
        return Err(Error::invalid_hint(
            "--gpu-budget lists positive MiB",
            "pass --gpu-budget 64,128 or repeat --gpu-budget",
        ));
    }
    let budgets: Vec<Option<u64>> = if arguments.budgets.is_empty() {
        vec![None]
    } else {
        arguments.budgets.iter().copied().map(Some).collect()
    };
    for budget in budgets.iter().flatten() {
        crate::render::budget_bytes(Some(*budget))?;
    }
    Ok(budgets)
}

fn render(arguments: BenchRenderArgs) -> Result<String, Error> {
    let mut stream = Stream::new(arguments.events, arguments.control);
    let mut input = Input::new(arguments.control, Cancel::new());
    stream.start(format!("bench render {}", arguments.input));
    match render_report(&arguments, &mut stream, &mut input, None) {
        Ok(report) => {
            stream.done(false);
            finished(stream, &report, arguments.output)
        }
        Err(error) => Err(abort_error(stream, &mut input, error)),
    }
}

fn append_image_metrics(run: &mut BenchRun, actual: &Path, reference: &Path) -> Result<(), Error> {
    let scores = image::compare_files(actual, reference).map_err(Error::failed)?;
    run.higher("image_ssim", scores.ssim(), "ratio");
    run.higher("image_psnr_db", scores.psnr_db(), "db");
    run.lower("image_mae", scores.mae(), "ratio");
    run.higher("image_correlation", scores.correlation(), "ratio");
    run.higher("image_foreground", scores.foreground(), "ratio");
    run.higher("image_luma", scores.luma(), "ratio");
    Ok(())
}

fn render_report(
    arguments: &BenchRenderArgs,
    stream: &mut Stream,
    input: &mut Input,
    reference: Option<&Path>,
) -> Result<BenchReport, Error> {
    let budgets = validate_render(arguments)?;
    let matrix = budgets.len() > 1;
    let total = budgets.len() * arguments.repeats;
    let scratch = Scratch::new("render")?;
    let mut report = BenchReport::new("render", arguments.input.clone(), total);
    let mut ordinal = 0usize;
    for budget in budgets {
        let budget_bytes = crate::render::budget_bytes(budget)?;
        for index in 0..arguments.repeats {
            ordinal += 1;
            input.poll_cancel(stream);
            if input.cancelled() {
                return Err(Error::failed("cancelled"));
            }
            stream.stage_detail(Stage::Render, format!("{} {}", ordinal, total));
            let output = scratch.path().join(format!("render-{}.png", ordinal));
            let request = crate::render::Request {
                input: arguments.input.clone(),
                output,
                series: arguments.series.unwrap_or(0),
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
                        let cancelled = fault == grana_fault::Fault::Cancelled || input.cancelled();
                        let detail = match cancelled {
                            true => "cancelled".to_string(),
                            false => fault.to_string(),
                        };
                        return Err(Error::failed(detail));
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
            let orientation = grana_raster::text(&rendered, grana_volume::ORIENTATION_KEY)
                .map_err(|error| {
                    Error::failed(format!("failed to read {}: {error}", rendered.display()))
                })?;
            let matches = orientation.as_deref().is_some_and(|text| {
                text.split("; ").any(|part| {
                    part.strip_prefix("convention=")
                        .is_some_and(|name| name == expected.name())
                })
            });
            run.higher("orientation_ok", if matches { 1.0 } else { 0.0 }, "flag");
            if let Some(reference) = reference {
                append_image_metrics(&mut run, &rendered, reference)?;
            }
            report.push(run);
            stream.progress("bench", ordinal, total);
        }
    }
    Ok(report)
}

fn analyze(arguments: BenchAnalyzeArgs) -> Result<String, Error> {
    let mut stream = Stream::new(arguments.events, arguments.control);
    let mut input = Input::new(arguments.control, Cancel::new());
    stream.start(format!("bench analyze {}", arguments.protocol.display()));
    match analyze_report(&arguments, &mut stream, &mut input, None, None) {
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
) -> Result<BenchReport, Error> {
    positive_repeats(arguments.repeats)?;
    if arguments.jobs == Some(0) {
        return Err(Error::invalid_hint(
            "--jobs must be a positive whole number",
            "omit --jobs or pass 1..16",
        ));
    }
    let protocol = Protocol::read(&arguments.protocol)?;
    let (group, selection) = crate::selection::resolve(arguments.selection.clone())?;
    let datasets = discover(&arguments.datasets, protocol.stitch())
        .map_err(|error| {
            Error::failed(format!(
                "failed to read the datasets in {}: {error}",
                arguments.datasets.display()
            ))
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
    for index in 0..arguments.repeats {
        input.poll_cancel(stream);
        if input.cancelled() {
            return Err(Error::failed("cancelled"));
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
            jobs: arguments.jobs.unwrap_or_else(grana_pipeline::default_jobs),
            memory: None,
            project: false,
            channels: false,
            resume: index > 0,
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
        let cancelled = loop {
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
        if cancelled || input.cancelled() {
            return Err(Error::failed("cancelled"));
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
        if let Some(golden) = golden {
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
            append_image_metrics(&mut run, &actual, reference)?;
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
    let mut stream = Stream::new(arguments.events, arguments.control);
    let mut input = Input::new(arguments.control, Cancel::new());
    stream.start(format!(
        "bench stitch {} {}",
        arguments.folder, arguments.grid
    ));
    match stitch_report(&arguments, &mut stream, &mut input) {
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
    .map_err(|detail| Error::failed(format!("failed to read the tiles: {detail}")))?;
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
        "stitch",
        format!("{} {}", arguments.folder, arguments.grid),
        arguments.repeats,
    );
    for index in 0..arguments.repeats {
        input.poll_cancel(stream);
        if input.cancelled() {
            return Err(Error::failed("cancelled"));
        }
        stream.stage_detail(
            Stage::Render,
            format!("{} {}", index + 1, arguments.repeats),
        );
        let scratch = Scratch::new("stitch")?;
        let request = grana_stitch::Request {
            tiles: folder.tiles().to_vec(),
            output: scratch.path().join("stitched.ome.zarr"),
            rows,
            columns,
            channel: arguments.channel,
            series: arguments.series,
            scene: false,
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
                let detail = if cancel.cancelled() {
                    "cancelled".to_string()
                } else {
                    format!("the stitch failed: {error}")
                };
                return Err(Error::failed(detail));
            }
        };
        input.poll_cancel(stream);
        if cancel.cancelled() {
            return Err(Error::failed("cancelled"));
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
        budgets,
        events: false,
        control: false,
        output: None,
    };
    let reference = scenario
        .reference
        .as_ref()
        .map(|path| resolve_local(base, path));
    let mut report = render_report(&arguments, stream, input, reference.as_deref())?;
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
) -> Result<BenchReport, Error> {
    let datasets = resolve_text(base, &scenario.datasets);
    let arguments = BenchAnalyzeArgs {
        protocol: resolve_local(base, &scenario.protocol),
        datasets: PathBuf::from(datasets),
        jobs: scenario.jobs,
        repeats: scenario.repeats,
        events: false,
        control: false,
        output: None,
        selection: crate::command::SelectionArgs {
            group: scenario.group.clone(),
            select: scenario.select.clone(),
        },
    };
    let golden = scenario
        .golden
        .as_ref()
        .map(|path| golden::Golden::read(&resolve_local(base, path)))
        .transpose()
        .map_err(|detail| {
            Error::invalid_hint(
                detail,
                "fix the golden file; expected format = 1 with unique [[metric]] entries",
            )
        })?;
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
) -> Result<BenchReport, Error> {
    let arguments = BenchStitchArgs {
        folder: resolve_text(base, &scenario.folder),
        grid: scenario.grid.clone(),
        channel: scenario.channel,
        series: scenario.series,
        repeats: scenario.repeats,
        events: false,
        control: false,
        output: None,
    };
    stitch_report(&arguments, stream, input)
}

fn cache_scenario(
    scenario: &CacheScenario,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<BenchReport, Error> {
    input.poll_cancel(stream);
    if input.cancelled() {
        return Err(Error::failed("cancelled"));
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
        return Err(Error::failed("cancelled"));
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
        width: scenario.width.unwrap_or(128),
        height: scenario.height.unwrap_or(128),
        series: None,
        frame: scenario.frame.or(Some(0)),
        transparent: false,
        projection: None,
        convention: None,
        params: None,
        repeats: 1,
        budgets: Vec::new(),
        events: false,
        control: false,
        output: None,
    };
    let render_ok = match render_report(&arguments, stream, input, None) {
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
        return Err(Error::failed("cancelled"));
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
            return Err(Error::failed("cancelled"));
        }
        let mut run = s3_repeat(scenario, &root, &bucket, prefix, stream, input)?;
        run.label = format!("run-{}", repeat + 1);
        report.push(run);
    }
    Ok(report)
}

fn suite(arguments: BenchSuiteArgs) -> Result<String, Error> {
    let suite = Suite::read(&arguments.manifest).map_err(|detail| {
        Error::invalid_hint(
            detail,
            "fix the suite manifest; each [[scenario]] needs name, kind and its fields",
        )
    })?;
    if arguments.thresholds.is_some() && arguments.output.is_none() {
        return Err(Error::invalid_hint(
            "--thresholds needs --output <report.toml>",
            "pass --output <report.toml> together with --thresholds",
        ));
    }
    let thresholds = arguments
        .thresholds
        .as_ref()
        .map(|path| Thresholds::read(path))
        .transpose()
        .map_err(Error::failed)?;
    let base = arguments
        .manifest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let name = suite.name.clone().unwrap_or_else(|| {
        arguments
            .manifest
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("suite")
            .to_string()
    });
    let mut stream = Stream::new(arguments.events, arguments.control);
    let mut input = Input::new(arguments.control, Cancel::new());
    stream.start(format!("bench suite {}", arguments.manifest.display()));
    let total = suite.scenarios.len();
    let mut report = SuiteReport::new(name);
    for (index, scenario) in suite.scenarios.iter().enumerate() {
        input.poll_cancel(&mut stream);
        if input.cancelled() {
            return Err(abort_error(stream, &mut input, Error::failed("cancelled")));
        }
        stream.emit(
            "step",
            format!("scenario {} {} {}", index + 1, total, scenario.name()),
        );
        let cache = Scratch::new("suite-cache")?;
        let _cache_env = CacheEnv::isolate(cache.path());
        let outcome = match scenario {
            Scenario::Render(render) => render_scenario(render, &base, &mut stream, &mut input),
            Scenario::Analyze(analyze) => analyze_scenario(analyze, &base, &mut stream, &mut input),
            Scenario::Stitch(stitch) => stitch_scenario(stitch, &base, &mut stream, &mut input),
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
        stream.progress("suite", index + 1, total);
    }
    let mut text = report.to_toml().map_err(Error::failed)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if let Some(path) = &arguments.output {
        write_text(&text, path)?;
    }
    let mut output = String::new();
    if let Some(thresholds) = &thresholds {
        let comparison = match grana_bench::check_suite(&report, thresholds) {
            Ok(comparison) => comparison,
            Err(detail) => {
                return Err(abort_error(stream, &mut input, Error::failed(detail)));
            }
        };
        for line in comparison.lines() {
            output.push_str(line);
            output.push('\n');
        }
        if !comparison.ok() {
            let detail = format!("{} threshold violations", comparison.regressions());
            stream.failed(&detail);
            if stream.streaming() {
                stream.line(output);
                return Err(Error::failed(detail).coded(crate::Code::Check));
            }
            return Err(Error::failed_with(detail, output).coded(crate::Code::Check));
        }
    }
    match &arguments.output {
        Some(path) => {
            output = format!("{}\n{output}", path.display());
        }
        None => {
            let mut raw = text;
            raw.push_str(&output);
            output = raw;
        }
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
    let store = grana_bench::BaselineStore::default_store().map_err(Error::failed)?;
    let (baseline, candidate) = match (arguments.baseline, arguments.candidate) {
        (Some(first), Some(second)) => (
            BenchReport::read(&first).map_err(Error::failed)?,
            BenchReport::read(&second).map_err(Error::failed)?,
        ),
        (Some(candidate_path), None) => {
            let candidate = BenchReport::read(&candidate_path).map_err(Error::failed)?;
            let baseline = store
                .load(&candidate.machine, &candidate.kind)
                .map_err(Error::failed)?
                .ok_or_else(|| {
                    Error::failed(format!(
                        "no stored {} baseline for {}; run `grana bench baseline save {}`",
                        candidate.kind,
                        candidate.machine,
                        candidate_path.display()
                    ))
                })?;
            (baseline, candidate)
        }
        (None, _) => {
            return Err(Error::invalid(
                "compare needs a candidate report or a baseline and candidate report",
            ));
        }
    };
    let comparison =
        grana_bench::compare(&baseline, &candidate, arguments.tolerance).map_err(Error::failed)?;
    let mut output = comparison.lines().join("\n");
    output.push('\n');
    if comparison.ok() {
        if arguments.update {
            let path = store.save(&candidate).map_err(Error::failed)?;
            output.push_str(&format!("baseline {}\n", path.display()));
        }
        Ok(output)
    } else {
        Err(Error::failed_with(
            format!("{} benchmark regressions", comparison.regressions()),
            output,
        )
        .coded(crate::Code::Check))
    }
}

fn baseline(command: BenchBaselineCommand) -> Result<String, Error> {
    let store = grana_bench::BaselineStore::default_store().map_err(Error::failed)?;
    match command {
        BenchBaselineCommand::Save { report } => {
            let report = BenchReport::read(&report).map_err(Error::failed)?;
            let path = store.save(&report).map_err(Error::failed)?;
            Ok(format!("{}\n", path.display()))
        }
        BenchBaselineCommand::List => {
            let machine = grana_bench::machine_class();
            let entries = store.list(&machine).map_err(Error::failed)?;
            let mut output = String::new();
            for entry in entries {
                output.push_str(&format!(
                    "baseline {} {} {}\n",
                    entry.kind,
                    entry.target,
                    entry.path.display()
                ));
            }
            Ok(output)
        }
    }
}

fn check(arguments: BenchCheckArgs) -> Result<String, Error> {
    let text = std::fs::read_to_string(&arguments.report).map_err(|error| {
        Error::failed(format!(
            "failed to read {}: {error}",
            arguments.report.display()
        ))
    })?;
    let thresholds = Thresholds::read(&arguments.thresholds).map_err(Error::failed)?;
    let comparison = grana_bench::check_text(&text, &thresholds)
        .map_err(|detail| Error::failed(format!("{}: {detail}", arguments.report.display())))?;
    let mut output = comparison.lines().join("\n");
    output.push('\n');
    if comparison.ok() {
        Ok(output)
    } else {
        Err(Error::failed_with(
            format!("{} threshold violations", comparison.regressions()),
            output,
        )
        .coded(crate::Code::Check))
    }
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
