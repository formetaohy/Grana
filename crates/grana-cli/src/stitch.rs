use std::path::Path;

use grana_event::{Control as Input, Stream};

use crate::Error;
use crate::command::StitchArgs;

pub(crate) fn run(arguments: StitchArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    match execute(arguments, &mut stream, &mut input) {
        Ok(text) => {
            stream.emit("done", "cancelled=false");
            stream.line(text);
            Ok(stream.finish())
        }
        Err(error) => {
            if input.cancelled() {
                stream.emit("done", "cancelled=true");
            } else {
                stream.emit("failed", error.to_string());
            }
            let detail = error.to_string();
            Err(match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            })
        }
    }
}

fn execute(arguments: StitchArgs, stream: &mut Stream, input: &mut Input) -> Result<String, Error> {
    stream.emit(
        "start",
        format!("stitch {} {}", arguments.folder, arguments.grid),
    );
    let cancel = input.cancel().clone();
    let grid = grid_size(&arguments.grid)
        .ok_or_else(|| Error::invalid("the grid must look like <rows>x<cols>"))?;
    let (rows, columns) = grid;
    let folder = if grana_image::is_remote(&arguments.folder) {
        grana_stitch::folder_remote(&arguments.folder)
    } else {
        grana_stitch::folder(Path::new(&arguments.folder))
    }
    .map_err(|detail| Error::failed(format!("failed to read the tiles: {detail}")))?;
    if rows * columns != folder.count() {
        return Err(Error::invalid(format!(
            "the {columns} x {rows} grid does not cover {} tiles",
            folder.count()
        )));
    }
    if arguments.series >= folder.series() {
        return Err(Error::invalid(format!(
            "the tiles hold {} series and series {} was requested",
            folder.series(),
            arguments.series
        )));
    }
    if arguments.channel >= folder.channels(arguments.series).len() {
        return Err(Error::invalid(format!(
            "the tiles name {} channels in series {} and channel {} was requested",
            folder.channels(arguments.series).len(),
            arguments.series,
            arguments.channel
        )));
    }
    let request = grana_stitch::Request {
        tiles: folder.tiles().to_vec(),
        output: arguments.output.clone(),
        rows,
        columns,
        channel: arguments.channel,
        series: arguments.series,
    };
    let mut stage = None;
    let mut reported = (usize::MAX, 0usize);
    let mut progress = |current: grana_stitch::Stage, done: usize, total: usize| {
        input.poll_cancel(stream);
        if stage != Some(current) {
            stage = Some(current);
            stream.emit(
                "step",
                match current {
                    grana_stitch::Stage::Register => "register",
                    grana_stitch::Stage::Write => "write",
                },
            );
            reported = (usize::MAX, 0);
        }
        if (done, total) != reported {
            reported = (done, total);
            stream.emit("progress", format!("{done} {total}"));
        }
    };
    let summary = grana_stitch::stitch(&request, &cancel, &mut progress).map_err(|error| {
        if cancel.cancelled() {
            Error::failed("cancelled")
        } else {
            Error::failed(format!("the stitch failed: {error}"))
        }
    })?;
    input.poll_cancel(stream);
    if cancel.cancelled() {
        return Err(Error::failed("cancelled"));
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
