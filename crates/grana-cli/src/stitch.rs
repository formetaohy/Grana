use serde::Serialize;

use crate::Error;
use crate::command::StitchArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct StitchResult {
    output: String,
    width: u32,
    height: u32,
    depth: u32,
    channels: usize,
    frames: u32,
    levels: usize,
    tiles: usize,
    bytes: u64,
}

pub(crate) fn run(arguments: StitchArgs) -> Result<Reply, Error> {
    let grid = grid_size(&arguments.grid)
        .ok_or_else(|| Error::invalid("the grid must look like <rows>x<cols>"))?;
    let (rows, columns) = grid;
    let folder = grana_stitch::folder(&arguments.folder)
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
    let summary = grana_stitch::stitch(&request, &grana_exec::Cancel::new())
        .map_err(|error| Error::failed(format!("the stitch failed: {error}")))?;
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
    let output = arguments.output.display().to_string();
    let text = format!(
        "stitched {}x{}x{} {} channels {} frames {} levels {mebibytes:.1} MiB\n{output}\n",
        summary.width(),
        summary.height(),
        summary.depth(),
        summary.channels(),
        summary.frames(),
        summary.levels(),
    );
    Reply::new(
        text,
        StitchResult {
            output,
            width: summary.width(),
            height: summary.height(),
            depth: summary.depth(),
            channels: summary.channels(),
            frames: summary.frames(),
            levels: summary.levels(),
            tiles: summary.offsets().len(),
            bytes: summary.bytes(),
        },
    )
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
