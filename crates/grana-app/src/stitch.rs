use std::path::PathBuf;
use std::process::ExitCode;

use grana_i18n::console;
use grana_stitch::Request;

pub fn command(arguments: &[String]) -> Option<ExitCode> {
    let mut paths = Vec::new();
    let mut channel = 0usize;
    let mut series = 0usize;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--channel" => {
                channel = arguments.get(index + 1)?.parse().ok()?;
                index += 2;
            }
            "--series" => {
                series = arguments.get(index + 1)?.parse().ok()?;
                index += 2;
            }
            option if option.starts_with("--") => return None,
            value => {
                paths.push(value.to_string());
                index += 1;
            }
        }
    }
    let [folder, output, grid] = paths.as_slice() else {
        return None;
    };
    let (rows, columns) = grid_size(grid)?;
    if let Err(detail) = crate::cli::configure_budget() {
        grana_log::error!(target: "grana::stitch", "{detail}");
        grana_log::alert!("{detail}");
        return Some(ExitCode::FAILURE);
    }
    let language = crate::cli::language();
    let folder = match grana_stitch::folder(std::path::Path::new(folder)) {
        Ok(folder) => folder,
        Err(detail) => {
            grana_log::error!(target: "grana::stitch", %detail, "failed to read the tiles");
            grana_log::alert!(
                "{}",
                console::tiles_unreadable(language, &detail.to_string())
            );
            return Some(ExitCode::FAILURE);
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
        return Some(ExitCode::FAILURE);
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
        return Some(ExitCode::FAILURE);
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
        return Some(ExitCode::FAILURE);
    }
    let request = Request {
        tiles: folder.tiles().to_vec(),
        output: PathBuf::from(output),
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
            Some(ExitCode::SUCCESS)
        }
        Err(error) => {
            grana_log::error!(target: "grana::stitch", %error, "the stitch failed");
            grana_log::alert!("{}", console::stitch_failed(language, &error.to_string()));
            Some(ExitCode::FAILURE)
        }
    }
}

fn grid_size(text: &str) -> Option<(usize, usize)> {
    let (rows, columns) = text.split_once(['x', 'X'])?;
    let rows = rows.parse().ok()?;
    let columns = columns.parse().ok()?;
    (rows > 0 && columns > 0).then_some((rows, columns))
}
