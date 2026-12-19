use std::path::PathBuf;

use crate::Error;
use crate::command::InspectArgs;

fn number(value: f32) -> String {
    value.to_string()
}

pub(crate) fn run(arguments: InspectArgs) -> Result<String, Error> {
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
    let channels = pyramid.channels();
    let mut output = String::new();
    output.push_str(&format!("name {}\n", image.resolved_name()));
    output.push_str(&format!(
        "format {}\n",
        image
            .format()
            .map(|format| format!("{format:?}"))
            .unwrap_or_else(|| "unknown".to_string())
    ));
    output.push_str(&format!(
        "series {} of {}\n",
        image.selected() + 1,
        image.series().len()
    ));
    output.push_str(&format!(
        "extent {}x{}x{}\n",
        extent.x(),
        extent.y(),
        extent.z()
    ));
    output.push_str(&format!("frames {}\n", pyramid.frame_count()));
    output.push_str(&format!("interval {}\n", number(pyramid.frame_interval())));
    output.push_str(&format!(
        "spacing {}x{}x{}\n",
        number(spacing.x()),
        number(spacing.y()),
        number(spacing.z())
    ));
    output.push_str(&format!(
        "levels {} ({} stored)\n",
        pyramid.level_count(),
        pyramid.stored()
    ));
    output.push_str(&format!("channels {}\n", channels.len()));
    for (index, channel) in channels.iter().enumerate() {
        let labels = channel
            .labels()
            .map(|labels| format!(" labels={labels}"))
            .unwrap_or_default();
        output.push_str(&format!(
            "channel {} {} {:?}{labels}\n",
            index,
            channel.name(),
            channel.format()
        ));
    }
    Ok(output)
}
