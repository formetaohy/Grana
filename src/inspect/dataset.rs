use std::path::PathBuf;

use grana_core::Spacing;
use grana_image::{Image, Selection, Source};

use crate::format::Table;

use super::spatial;

pub(super) fn source(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &Selection,
    spacing: Option<Spacing>,
    time_pages: bool,
) -> Source {
    let source = if input.starts_with("s3://")
        || input.starts_with("http://")
        || input.starts_with("https://")
    {
        Source::remote_series(input.to_string(), series)
    } else {
        Source::file_series(PathBuf::from(input), series)
    };
    source
        .with_group(group.map(str::to_string))
        .with_selection(selection.clone())
        .with_spacing(spacing)
        .with_time_pages(time_pages)
}

pub(super) fn summary(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &Selection,
    spacing: Option<Spacing>,
    time_pages: bool,
    stats: bool,
) -> Result<String, String> {
    let source = source(input, series, group, selection, spacing, time_pages);
    let inventory = grana_image::spatial_inventory(&source).map_err(|error| error.to_string())?;
    let image = match Image::open_metadata(&source) {
        Ok(image) => image,
        Err(error) => {
            let image_group =
                group.is_some_and(|group| group.trim_matches('/').starts_with("images/"));
            if inventory.is_some()
                && (inventory
                    .as_ref()
                    .is_some_and(|held| held.images().is_empty())
                    || (group.is_some() && !image_group))
            {
                let mut output = format!("spatialdata {input}\n");
                if let Some(inventory) = &inventory {
                    spatial::append(&mut output, inventory);
                }
                return Ok(output);
            }
            return Err(error.to_string());
        }
    };
    let format = image
        .format()
        .map(|format| format!("{format:?}").to_lowercase())
        .unwrap_or_else(|| "unknown".to_string());
    let mut output = format!("{format} {}\n", image.resolved_name());
    if image.series().len() > 1 {
        output.push_str(&format!(
            "  series {}/{}\n",
            image.selected() + 1,
            image.series().len()
        ));
    }
    image_summary(&mut output, &image);
    if stats {
        let summaries = image
            .exact_statistics()
            .map_err(|error| error.to_string())?;
        append_statistics(&mut output, &summaries);
    }
    if let Some(scene) = image.scene_info() {
        crate::scene::append(&mut output, "  ", &scene);
    }
    if let Some(inventory) = &inventory {
        spatial::append(&mut output, inventory);
    }
    Ok(output)
}

pub(super) fn image_summary(output: &mut String, image: &Image) {
    let pyramid = image.pyramid();
    let level = pyramid.level(0);
    let extent = level.extent();
    let spacing = level.spacing();
    let frames = pyramid.frame_count();
    let dt = match frames > 1 {
        true => format!(", dt {}", number(pyramid.frame_interval())),
        false => String::new(),
    };
    let calibration = pyramid.calibration();
    output.push_str(&format!(
        "  volume {}x{}x{} voxels, {}, spacing {}x{}x{}, {} calibration, levels {}/{}\n",
        extent.x(),
        extent.y(),
        extent.z(),
        crate::format::noun(frames as usize, "frame") + &dt,
        number(spacing.x()),
        number(spacing.y()),
        number(spacing.z()),
        grana_format::zarr::calibration_name(calibration),
        pyramid.level_count(),
        pyramid.stored(),
    ));
    if calibration == grana_core::Calibration::Assumed && extent.z() > 1 {
        output.push_str(
            "  hint z spacing is assumed from xy; pass --spacing X,Y,Z with the recorded axial step\n",
        );
    }
    let orientations = pyramid.orientations();
    if orientations.iter().any(Option::is_some) {
        let label = |orientation: Option<grana_core::Orientation>| {
            orientation.map_or_else(|| "-".to_string(), |value| value.name().to_string())
        };
        output.push_str(&format!(
            "  orientation x={} y={} z={}\n",
            label(orientations[0]),
            label(orientations[1]),
            label(orientations[2])
        ));
    }
    let channels = pyramid.channels();
    output.push_str(&format!("  channels {}\n", channels.len()));
    if channels.is_empty() {
        return;
    }
    let labels = channels.iter().any(|channel| channel.labels().is_some());
    let mut table = match labels {
        true => Table::new(&["#", "name", "format", "labels"]),
        false => Table::new(&["#", "name", "format"]),
    };
    for (index, channel) in channels.iter().enumerate() {
        let mut row = vec![
            index.to_string(),
            channel.name().to_string(),
            format!("{:?}", channel.format()),
        ];
        if labels {
            row.push(
                channel
                    .labels()
                    .map_or_else(|| "-".to_string(), |labels| labels.to_string()),
            );
        }
        table.push(row);
    }
    output.push_str(&table.render_indented("    "));
}

fn number(value: f32) -> String {
    value.to_string()
}

fn append_statistics(output: &mut String, summaries: &[grana_core::DistributionSummary]) {
    if summaries.is_empty() {
        return;
    }
    output.push_str("  statistics\n");
    let mut table = Table::new(&[
        "#", "count", "mean", "std", "min", "p01", "p50", "p99", "max",
    ]);
    for (index, summary) in summaries.iter().enumerate() {
        table.push(vec![
            index.to_string(),
            summary.count().to_string(),
            statistic(summary.mean()),
            statistic(summary.std()),
            statistic(summary.min()),
            statistic(summary.p01()),
            statistic(summary.p50()),
            statistic(summary.p99()),
            statistic(summary.max()),
        ]);
    }
    output.push_str(&table.render_indented("    "));
}

fn statistic(value: f64) -> String {
    match value == 0.0 {
        true => "0".to_string(),
        false => value.to_string(),
    }
}
