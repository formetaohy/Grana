use std::path::PathBuf;

use serde::Serialize;

use crate::Error;
use crate::command::InspectArgs;
use crate::output::Reply;

fn number(value: f32) -> String {
    value.to_string()
}

#[derive(Serialize)]
struct ChannelSummary {
    index: usize,
    name: String,
    format: String,
    labels: Option<u32>,
}

#[derive(Serialize)]
struct DatasetInfo {
    name: String,
    format: Option<String>,
    series: usize,
    series_count: usize,
    extent: [u32; 3],
    frames: u32,
    interval: f32,
    spacing: [f32; 3],
    levels: usize,
    stored_levels: usize,
    channels: Vec<ChannelSummary>,
}

pub(crate) fn run(arguments: InspectArgs) -> Result<Reply, Error> {
    let series = arguments.series.unwrap_or(0);
    let source = if arguments.input.starts_with("s3://")
        || arguments.input.starts_with("http://")
        || arguments.input.starts_with("https://")
    {
        grana_image::Source::remote_series(arguments.input.clone(), series)
    } else {
        grana_image::Source::file_series(PathBuf::from(&arguments.input), series)
    };
    let image =
        grana_image::Image::open(&source).map_err(|error| Error::failed(error.to_string()))?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let channels = pyramid
        .channels()
        .iter()
        .enumerate()
        .map(|(index, channel)| ChannelSummary {
            index,
            name: channel.name().to_string(),
            format: format!("{:?}", channel.format()),
            labels: channel.labels(),
        })
        .collect::<Vec<_>>();
    let info = DatasetInfo {
        name: image.resolved_name().to_string(),
        format: image.format().map(|format| format!("{format:?}")),
        series: image.selected(),
        series_count: image.series().len(),
        extent: [extent.x(), extent.y(), extent.z()],
        frames: pyramid.frame_count(),
        interval: pyramid.frame_interval(),
        spacing: [spacing.x(), spacing.y(), spacing.z()],
        levels: pyramid.level_count(),
        stored_levels: pyramid.stored(),
        channels,
    };
    let mut text = String::new();
    text.push_str(&format!("name {}\n", info.name));
    text.push_str(&format!(
        "format {}\n",
        info.format.as_deref().unwrap_or("unknown")
    ));
    text.push_str(&format!(
        "series {} of {}\n",
        info.series + 1,
        info.series_count
    ));
    text.push_str(&format!(
        "extent {}x{}x{}\n",
        info.extent[0], info.extent[1], info.extent[2]
    ));
    text.push_str(&format!("frames {}\n", info.frames));
    text.push_str(&format!("interval {}\n", number(info.interval)));
    text.push_str(&format!(
        "spacing {}x{}x{}\n",
        number(info.spacing[0]),
        number(info.spacing[1]),
        number(info.spacing[2])
    ));
    text.push_str(&format!(
        "levels {} ({} stored)\n",
        info.levels, info.stored_levels
    ));
    text.push_str(&format!("channels {}\n", info.channels.len()));
    for channel in &info.channels {
        let labels = channel
            .labels
            .map(|labels| format!(" labels={labels}"))
            .unwrap_or_default();
        text.push_str(&format!(
            "channel {} {} {}{labels}\n",
            channel.index, channel.name, channel.format
        ));
    }
    Reply::new(text, info)
}
