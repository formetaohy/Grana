use std::path::Path;

use grana_event::{Control as Input, Event, Stage, Stream};

use crate::command::StitchArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: StitchArgs) -> Result<String, Error> {
    grana_log::memory::reset_peak();
    let events = arguments.execution.events;
    let control = arguments.execution.control;
    let memory = crate::resources::mib_bytes(
        arguments.memory.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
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
            let hint = crate::recovery::text_hint(crate::recovery::Command::Stitch, &detail);
            Err(error.with_hint(hint).streamed(detail, output, streaming))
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
    stream.start("stitch", &arguments.folder);
    let cancel = input.cancel().clone();
    let grid = grid_size(&arguments.grid).ok_or_else(|| {
        Error::invalid_hint(
            "--grid must look like <rows>x<cols>",
            "pass rowsxcols, for example 2x3",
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
            format!("failed to read tiles: {detail}"),
            "pass a folder of tile images or a reachable remote url",
        )
        .coded(Code::Input)
    })?;
    if rows * columns != folder.count() {
        return Err(Error::invalid_hint(
            format!(
                "grid {columns}x{rows} does not cover {} tiles",
                folder.count()
            ),
            "match --grid to the tile count in the folder",
        ));
    }
    if arguments.series >= folder.series() {
        return Err(Error::invalid_hint(
            format!(
                "tiles hold {} series, series {} requested",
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
    let request = grana_stitch::Request {
        tiles: folder.tiles().to_vec(),
        output: arguments.output.clone(),
        rows,
        columns,
        channel: arguments.channel,
        series: arguments.series,
        scene: arguments.scene,
    };
    grana_plan::validate_target("stitch", &request.output, grana_plan::Shape::Directory).map_err(
        |error| {
            Error::hinted(
                error.to_string(),
                "choose a new output folder ending in .zarr or .ozx",
            )
            .coded(Code::Output)
        },
    )?;
    let fingerprint = grana_stitch::fingerprint(&request.tiles, request.options(), &cancel)
        .map_err(|error| {
            Error::hinted(
                format!("failed to fingerprint the tiles: {error}"),
                "run grana inspect on one tile to check its readable series and channels",
            )
            .coded(Code::Input)
        })?;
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
                "{} tiles, grid {}x{}, channel {}, series {}",
                folder.count(),
                rows,
                columns,
                arguments.channel,
                arguments.series
            ),
        )
        .step("register", "estimate overlaps")
        .step("restore", "restore intensities")
        .step(
            "write",
            match arguments.scene {
                true => format!(
                    "scene {} members to {}",
                    folder.count(),
                    request.output.display()
                ),
                false => format!("ome-zarr to {}", request.output.display()),
            },
        );
    if saved > 0 {
        plan = plan.step(
            "resume",
            format!("{chunks} verified chunks and {registration} verified frames"),
        );
    }
    stream.emit(crate::plan::event(&plan));
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&plan));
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
            Error::failed("cancelled").coded(Code::Cancelled)
        } else if error.to_string().contains("memory budget") {
            Error::hinted(
                format!("stitch failed: {error}"),
                "raise --memory-budget or shrink the extent, then rerun with --resume",
            )
            .coded(Code::Budget)
        } else {
            let detail = error.to_string();
            Error::hinted(
                format!("stitch failed: {detail}"),
                "fix tile inputs or raise --memory-budget, then rerun with --resume",
            )
            .coded(crate::recovery::text_code(&detail))
        }
    })?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled").coded(Code::Cancelled));
    }
    if crate::resources::report(stream, limits, 0) {
        let metrics = grana_metric::Metrics::capture();
        let detail = match memory {
            Some(budget) => format!(
                "stitch exceeded memory budget: mem_peak={} mem_budget={budget}; raise --memory-budget or shrink the extent, then --resume",
                metrics.peak_memory_bytes()
            ),
            None => "stitch exceeded its memory budget".to_string(),
        };
        return Err(Error::hinted(
            detail,
            "raise --memory-budget or shrink the extent, then rerun with --resume",
        )
        .coded(Code::Budget));
    }
    if summary.resumed() > 0 {
        stream.emit(Event::new("resumed").field("count", summary.resumed()));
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
    grana_artifact::record_path_with("stitch", &arguments.output, Some(&fingerprint)).map_err(
        |error| {
            Error::hinted(
                format!("the stitch finished but {error}"),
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
        crate::format::noun(summary.channels(), "channel"),
        crate::format::noun(summary.frames() as usize, "frame"),
        crate::format::noun(summary.levels(), "level"),
        crate::format::bytes(summary.bytes())
    ))
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
