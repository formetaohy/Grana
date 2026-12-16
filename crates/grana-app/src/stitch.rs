use std::path::PathBuf;
use std::process::ExitCode;

use grana_i18n::console;
use grana_stitch::Request;

#[derive(clap::Args)]
pub(crate) struct Tiles {
    folder: PathBuf,
    output: PathBuf,
    #[arg(value_name = "ROWSxCOLUMNS", value_parser = grid_size)]
    grid: (usize, usize),
    #[arg(long, default_value_t = 0)]
    channel: usize,
    #[arg(long, default_value_t = 0)]
    series: usize,
}

pub(crate) fn run(
    Tiles {
        folder,
        output,
        grid: (rows, columns),
        channel,
        series,
    }: Tiles,
) -> ExitCode {
    let language = crate::cli::language();
    let folder = match grana_stitch::folder(&folder) {
        Ok(folder) => folder,
        Err(detail) => {
            grana_log::error!(target: "grana::stitch", %detail, "failed to read the tiles");
            grana_log::alert!(
                "{}",
                console::tiles_unreadable(language, &detail.to_string())
            );
            return ExitCode::FAILURE;
        }
    };
    if rows * columns != folder.count() {
        grana_log::error!(
            target: "grana::stitch",
            rows,
            columns,
            tiles = folder.count(),
            "the grid does not cover the tiles"
        );
        grana_log::alert!(
            "{}",
            console::stitch_grid(language, columns, rows, folder.count())
        );
        return ExitCode::FAILURE;
    }
    if series >= folder.series() {
        grana_log::error!(
            target: "grana::stitch",
            series,
            series_count = folder.series(),
            "the series is not present in the tiles"
        );
        grana_log::alert!(
            "{}",
            console::stitch_series(language, series, folder.series())
        );
        return ExitCode::FAILURE;
    }
    if channel >= folder.channels(series).len() {
        grana_log::error!(
            target: "grana::stitch",
            channel,
            channels = folder.channels(series).len(),
            "the channel is not present in the tiles"
        );
        grana_log::alert!(
            "{}",
            console::stitch_channel(language, series, channel, folder.channels(series).len())
        );
        return ExitCode::FAILURE;
    }
    let request = Request {
        tiles: folder.tiles().to_vec(),
        output,
        rows,
        columns,
        channel,
        series,
    };
    match grana_stitch::stitch(&request, &grana_exec::Cancel::new()) {
        Ok(summary) => {
            grana_log::info!(
                target: "grana::stitch",
                output = %request.output.display(),
                width = summary.width(),
                height = summary.height(),
                depth = summary.depth(),
                tiles = summary.offsets().len(),
                "the stitched volume was written"
            );
            grana_log::out!(
                "{}",
                console::stitch_summary(
                    language,
                    &console::Stitched {
                        width: summary.width(),
                        height: summary.height(),
                        depth: summary.depth(),
                        channels: summary.channels(),
                        frames: summary.frames(),
                        tiles: summary.offsets().len(),
                        series: summary.series() + 1,
                        levels: summary.levels(),
                        mebibytes: summary.bytes() as f64 / (1024.0 * 1024.0),
                    }
                )
            );
            for (index, offset) in summary.offsets().iter().enumerate() {
                grana_log::out!(
                    "{}",
                    console::tile_at(language, index + 1, offset[0], offset[1])
                );
            }
            grana_log::out!("{}", request.output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            grana_log::error!(target: "grana::stitch", %error, "the stitch failed");
            grana_log::alert!("{}", console::stitch_failed(language, &error.to_string()));
            ExitCode::FAILURE
        }
    }
}

fn grid_size(text: &str) -> Result<(usize, usize), &'static str> {
    const INVALID: &str = "expected a positive ROWSxCOLUMNS grid";
    let (rows, columns) = text.split_once(['x', 'X']).ok_or(INVALID)?;
    let rows: usize = rows.parse().map_err(|_| INVALID)?;
    let columns = columns.parse().map_err(|_| INVALID)?;
    match rows.checked_mul(columns) {
        None | Some(0) => Err(INVALID),
        Some(_) => Ok((rows, columns)),
    }
}
