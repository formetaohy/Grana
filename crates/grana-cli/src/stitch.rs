use std::path::Path;

use grana_stitch::Request;

use crate::Error;
use crate::command::StitchArgs;

pub(crate) fn run(arguments: StitchArgs) -> Result<String, Error> {
    let grid = grid_size(&arguments.grid)
        .ok_or_else(|| Error::command("the grid must look like <rows>x<cols>"))?;
    let (rows, columns) = grid;
    let folder = grana_stitch::folder(&arguments.folder)
        .map_err(|detail| Error::command(format!("failed to read the tiles: {detail}")))?;
    if rows * columns != folder.count() {
        return Err(Error::command(format!(
            "the {columns} x {rows} grid does not cover {} tiles",
            folder.count()
        )));
    }
    if arguments.series >= folder.series() {
        return Err(Error::command(format!(
            "the tiles hold {} series and series {} was requested",
            folder.series(),
            arguments.series
        )));
    }
    if arguments.channel >= folder.channels(arguments.series).len() {
        return Err(Error::command(format!(
            "the tiles name {} channels in series {} and channel {} was requested",
            folder.channels(arguments.series).len(),
            arguments.series,
            arguments.channel
        )));
    }
    let request = Request {
        tiles: folder.tiles().to_vec(),
        output: arguments.output.clone(),
        rows,
        columns,
        channel: arguments.channel,
        series: arguments.series,
    };
    let summary = grana_stitch::stitch(&request, &grana_exec::Cancel::new())
        .map_err(|error| Error::command(format!("the stitch failed: {error}")))?;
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
        Path::new(&arguments.output).display()
    ))
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
