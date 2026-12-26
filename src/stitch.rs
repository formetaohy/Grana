use std::path::Path;

use crate::command::StitchArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: StitchArgs) -> Result<String, Error> {
    grana_base::log::memory::reset_peak();
    let memory = crate::resources::mib_bytes(
        arguments.memory.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
    )?;
    let limits = crate::resources::Limits { gpu: None, memory };
    execute(arguments, memory, limits).map_err(|error| {
        let detail = error.to_string();
        let hint = crate::recovery::text_hint(crate::recovery::Command::Stitch, &detail);
        error.with_hint(hint)
    })
}

fn execute(
    arguments: StitchArgs,
    memory: Option<u64>,
    limits: crate::resources::Limits,
) -> Result<String, Error> {
    let cancel = grana_base::sync::Cancel::new();
    let grid = grid_size(&arguments.grid).ok_or_else(|| {
        Error::invalid_hint(
            "--grid must look like <rows>x<cols>",
            "pass rowsxcols, for example 2x3",
        )
    })?;
    let (rows, columns) = grid;
    let folder = if grana_image::is_remote(&arguments.folder) {
        grana_stitch::folder_remote_series(&arguments.folder, arguments.series)
    } else {
        grana_stitch::folder_series(Path::new(&arguments.folder), arguments.series)
    }
    .map_err(|detail| {
        Error::hinted(
            format!("failed to read tiles: {detail}"),
            "pass a folder of tile images, a multi-series mosaic file or a reachable remote url",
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
    if arguments.channel >= folder.channels().len() {
        return Err(Error::invalid_hint(
            format!(
                "tiles hold {} channels in series {}, channel {} requested",
                folder.channels().len(),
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
        positions_um: folder.positions_um().map(<[[f64; 2]]>::to_vec),
    };
    grana_artifact::plan::validate_target(
        "stitch",
        &request.output,
        grana_artifact::plan::Shape::Directory,
    )
    .map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a new output folder ending in .zarr or .ozx",
        )
        .coded(Code::Output)
    })?;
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
    let state = match grana_artifact::plan::State::of("stitch", &request.output, &fingerprint) {
        grana_artifact::plan::State::UpToDate => grana_artifact::plan::State::UpToDate,
        _ if saved > 0 => grana_artifact::plan::State::Resume,
        other => other,
    };
    let mut plan =
        grana_artifact::plan::Plan::new("stitch", &request.output, fingerprint.clone(), state)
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
            .step(
                "register",
                match folder.positions_um() {
                    Some(_) => "recorded tile positions",
                    None => "estimate overlaps",
                },
            )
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
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    if state == grana_artifact::plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&plan));
    }
    let mut progress = crate::progress::Progress::new();
    let mut update = |current: grana_stitch::Stage, done: usize, total: usize| {
        progress.update(current.name(), done, total);
    };
    let summary = grana_stitch::stitch_resumable_budgeted(
        &request,
        &fingerprint,
        arguments.resume,
        memory,
        &cancel,
        &mut update,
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
    progress.finish();
    if crate::resources::report(limits) {
        let metrics = grana_artifact::metric::Metrics::capture();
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
    grana_base::info!(
        target: "crate::stitch",
        output = %request.output.display(),
        width = summary.width(),
        height = summary.height(),
        depth = summary.depth(),
        tiles = summary.offsets().len(),
        "the stitched volume was written"
    );
    let positions_path = tile_positions_path(&arguments.output);
    let mut csv = String::from("tile,file,row,column,x_px,y_px,center_x_um,center_y_um\n");
    for (index, offset) in summary.offsets().iter().enumerate() {
        let row = index / request.columns;
        let column = index % request.columns;
        let x_px = offset[0];
        let y_px = offset[1];
        let center = summary.centers_um()[index];
        let label = request.tiles[index].label().replace('"', "\"\"");
        csv.push_str(&format!(
            "{},\"{label}\",{row},{column},{x_px:.4},{y_px:.4},{:.6},{:.6}\n",
            index + 1,
            center[0],
            center[1],
        ));
    }
    std::fs::write(&positions_path, csv).map_err(|error| {
        Error::hinted(
            format!("failed to write {}: {error}", positions_path.display()),
            "check the output directory permissions",
        )
        .coded(Code::Output)
    })?;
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
        "{}\n  volume {}x{}x{} voxels, {}, {}, {}, {}\n  tile positions {}\n",
        arguments.output.display(),
        summary.width(),
        summary.height(),
        summary.depth(),
        crate::format::noun(summary.channels(), "channel"),
        crate::format::noun(summary.frames() as usize, "frame"),
        crate::format::noun(summary.levels(), "level"),
        crate::format::bytes(summary.bytes()),
        positions_path.display(),
    ))
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}

fn tile_positions_path(output: &Path) -> std::path::PathBuf {
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let stem = output.file_stem().map_or_else(
        || "stitched".to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let stem = stem.strip_suffix(".ome").unwrap_or(&stem);
    parent.join(format!("{stem}.tile-positions.csv"))
}
