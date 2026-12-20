use std::path::Path;

use grana_event::{Control as Input, Stage, Stream};

use crate::Error;
use crate::command::StitchArgs;

pub(crate) fn run(arguments: StitchArgs) -> Result<String, Error> {
    grana_log::memory::reset_peak();
    let events = arguments.events;
    let control = arguments.control;
    let memory = crate::resources::mib_bytes(
        arguments.memory_budget,
        "--memory-budget",
        "pass a positive memory budget in MiB such as --memory-budget 4096",
    )?;
    let limits = crate::resources::Limits {
        gpu: None,
        memory,
        jobs: None,
    };
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    match execute(arguments, memory, limits, &mut stream, &mut input) {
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
            Err(error
                .with_hint(Some(
                    "fix the tile inputs or raise --memory-budget, then rerun with --resume to continue from verified checkpoints",
                ))
                .streamed(detail, output, streaming))
        }
    }
}

fn execute(
    arguments: StitchArgs,
    memory: Option<u64>,
    limits: crate::resources::Limits,
    stream: &mut Stream,
    input: &mut Input,
) -> Result<String, Error> {
    stream.start(format!("stitch {} {}", arguments.folder, arguments.grid));
    let cancel = input.cancel().clone();
    let grid = grid_size(&arguments.grid).ok_or_else(|| {
        Error::invalid_hint(
            "the grid must look like <rows>x<cols>",
            "pass the grid as rowsxcols, for example 2x3",
        )
    })?;
    let (rows, columns) = grid;
    let folder = if grana_image::is_remote(&arguments.folder) {
        grana_stitch::folder_remote(&arguments.folder)
    } else {
        grana_stitch::folder(Path::new(&arguments.folder))
    }
    .map_err(|detail| {
        Error::hinted(
            format!("failed to read the tiles: {detail}"),
            "pass a folder holding the tile images or a reachable remote url",
        )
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
            "run `grana inspect` on a tile to list its series and channels",
        ));
    }
    if arguments.channel >= folder.channels(arguments.series).len() {
        return Err(Error::invalid_hint(
            format!(
                "the tiles name {} channels in series {} and channel {} was requested",
                folder.channels(arguments.series).len(),
                arguments.series,
                arguments.channel
            ),
            "run `grana inspect` on a tile to list its series and channels",
        ));
    }
    let request = grana_stitch::Request {
        tiles: folder.tiles().to_vec(),
        output: arguments.output.clone(),
        rows,
        columns,
        channel: arguments.channel,
        series: arguments.series,
        scene: arguments.scene,
    };
    grana_plan::validate_target("stitch", &request.output, grana_plan::Shape::Directory)
        .map_err(|error| Error::failed(error.to_string()))?;
    let fingerprint = grana_stitch::fingerprint(&request.tiles, request.options(), &cancel)
        .map_err(|error| Error::failed(format!("failed to fingerprint the tiles: {error}")))?;
    let chunks = match arguments.resume {
        true => grana_format::zarr::resume_chunks(&request.output, &fingerprint),
        false => 0,
    };
    let registration = match arguments.resume {
        true => grana_stitch::saved_registration(&request.output, &fingerprint),
        false => 0,
    };
    let saved = chunks + registration;
    let state = match grana_plan::State::of("stitch", &request.output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if saved > 0 => grana_plan::State::Resume,
        other => other,
    };
    let mut plan = grana_plan::Plan::new("stitch", &request.output, fingerprint.clone(), state)
        .step(
            "prepare",
            format!(
                "{} tiles {}x{} channel {} series {}",
                folder.count(),
                rows,
                columns,
                arguments.channel,
                arguments.series
            ),
        )
        .step("register", "estimate tile overlaps")
        .step("restore", "restore tile intensities")
        .step(
            "write",
            match arguments.scene {
                true => format!(
                    "write ome-zarr 0.6 scene with {} members to {}",
                    folder.count(),
                    request.output.display()
                ),
                false => format!("write ome-zarr to {}", request.output.display()),
            },
        );
    if saved > 0 {
        plan = plan.step(
            "resume",
            format!("{chunks} verified chunks and {registration} verified frames"),
        );
    }
    stream.emit("plan", plan.event());
    if arguments.dry_run {
        return Ok(plan.dry_run());
    }
    if state == grana_plan::State::UpToDate {
        return Ok(plan.up_to_date());
    }
    let mut stage = None;
    let mut progress = |current: grana_stitch::Stage, done: usize, total: usize| {
        input.poll_cancel(stream);
        if stage != Some(current) {
            stage = Some(current);
            stream.stage(match current {
                grana_stitch::Stage::Prepare => Stage::Prepare,
                grana_stitch::Stage::Register => Stage::Register,
                grana_stitch::Stage::Restore => Stage::Restore,
                grana_stitch::Stage::Write => Stage::Write,
            });
        }
        stream.progress(current.name(), done, total);
    };
    let summary = grana_stitch::stitch_resumable_budgeted(
        &request,
        &fingerprint,
        arguments.resume,
        memory,
        &cancel,
        &mut progress,
    )
    .map_err(|error| {
        if cancel.cancelled() {
            Error::failed("cancelled")
        } else {
            Error::hinted(
                format!("the stitch failed: {error}"),
                "fix the tile inputs or raise --memory-budget, then rerun with --resume to continue from verified checkpoints",
            )
        }
    })?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
    }
    if crate::resources::report(stream, limits, 0) {
        let metrics = grana_metric::Metrics::capture();
        let detail = match memory {
            Some(budget) => format!(
                "the stitch exceeded the memory budget: peak_memory_bytes={} budget_bytes={budget}; raise --memory-budget or process a smaller extent, then rerun with --resume",
                metrics.peak_memory_bytes()
            ),
            None => "the stitch exceeded its memory budget".to_string(),
        };
        return Err(Error::failed(detail));
    }
    if summary.resumed() > 0 {
        stream.emit("resumed", summary.resumed());
    }
    grana_log::info!(
        target: "grana::stitch",
        output = %request.output.display(),
        width = summary.width(),
        height = summary.height(),
        depth = summary.depth(),
        tiles = summary.offsets().len(),
        "the stitched volume was written"
    );
    grana_artifact::record_path_with("stitch", &arguments.output, Some(&fingerprint))
        .map_err(|error| Error::failed(format!("the stitch finished but {error}")))?;
    let mebibytes = summary.bytes() as f64 / (1024.0 * 1024.0);
    Ok(format!(
        "stitched {}x{}x{} {} channels {} frames {} levels {mebibytes:.1} MiB\n{}\n",
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.channels(),
        summary.frames(),
        summary.levels(),
        arguments.output.display()
    ))
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
