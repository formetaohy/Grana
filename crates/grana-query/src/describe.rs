use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_pipeline::{DatasetResult, read_run};
use grana_project::{Project, Source};
use grana_store::{SPILL_BUDGET, SpillStore};
use grana_sync::Cancel;

use crate::table;

pub(crate) fn describe(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &grana_image::Selection,
) -> Result<String, String> {
    let path = Path::new(input);
    if grana_project::is_project(path) {
        return project_summary(path);
    }
    if path.is_file() {
        match path.file_name().and_then(|name| name.to_str()) {
            Some("run.toml") => {
                return batch_summary(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            Some("result.toml") => {
                return result_summary(path.parent().unwrap_or_else(|| Path::new(".")));
            }
            _ => {}
        }
    }
    if path.is_dir() && path.join("run.toml").is_file() {
        return batch_summary(path);
    }
    if path.is_dir() && path.join("result.toml").is_file() {
        return result_summary(path);
    }
    if let Some(project) = grana_project::package_project(path) {
        return project_summary(&project);
    }
    if path.is_file()
        && path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"))
    {
        return csv_summary(path);
    }
    dataset(input, series, group, selection)
}

fn number(value: f32) -> String {
    value.to_string()
}

fn names(values: &[String]) -> String {
    match values.is_empty() {
        true => "none".to_string(),
        false => values.join(", "),
    }
}

const SPATIAL_TABLE_MEMORY_HINT: u64 = 512 << 20;

fn spatial_summary(inventory: &grana_image::SpatialInventory) -> String {
    let mut output = String::new();
    output.push_str(&format!("spatial images {}\n", names(inventory.images())));
    output.push_str(&format!("spatial labels {}\n", names(inventory.labels())));
    output.push_str(&format!("spatial shapes {}\n", names(inventory.shapes())));
    output.push_str(&format!("spatial points {}\n", names(inventory.points())));
    let tables = inventory
        .tables()
        .iter()
        .map(|table| table.name().to_string())
        .collect::<Vec<_>>();
    output.push_str(&format!("spatial tables {}\n", names(&tables)));
    for table in inventory.tables() {
        let x = table.x().map_or_else(
            || "none".to_string(),
            |(rows, cols)| format!("{rows}x{cols}"),
        );
        output.push_str(&format!(
            "spatial table {} rows={} vars={} x={} columns={} variables={} layers={} obsm={} uns={} estimated_bytes={}\n",
            table.name(),
            table.rows(),
            table.vars(),
            x,
            names(table.obs_columns()),
            names(table.var_columns()),
            names(table.layers()),
            names(table.obsm()),
            names(table.uns()),
            table.estimated_bytes()
        ));
        if table.estimated_bytes() > SPATIAL_TABLE_MEMORY_HINT {
            output.push_str(&format!(
                "spatial notice table `{}` decodes to an estimated {:.1} MiB, above the {:.0} MiB memory limit; read it with column projection and row pages\n",
                table.name(),
                table.estimated_bytes() as f64 / (1024.0 * 1024.0),
                SPATIAL_TABLE_MEMORY_HINT as f64 / (1024.0 * 1024.0)
            ));
        }
    }
    for notice in inventory.notices() {
        output.push_str(&format!("spatial notice {notice}\n"));
    }
    output
}

fn dataset(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &grana_image::Selection,
) -> Result<String, String> {
    let source = if input.starts_with("s3://")
        || input.starts_with("http://")
        || input.starts_with("https://")
    {
        grana_image::Source::remote_series(input.to_string(), series)
    } else {
        grana_image::Source::file_series(PathBuf::from(input), series)
    }
    .with_group(group.map(str::to_string))
    .with_selection(selection.clone());
    let inventory = grana_image::spatial_inventory(&source).map_err(|error| error.to_string())?;
    let mut output = match &inventory {
        Some(inventory) => spatial_summary(inventory),
        None => String::new(),
    };
    let image = match grana_image::Image::open(&source) {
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
                return Ok(output);
            }
            return Err(error.to_string());
        }
    };
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let channels = pyramid.channels();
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
    if let Some(scene) = image.scene_info() {
        for line in scene.lines() {
            output.push_str(&format!("{line}\n"));
        }
    }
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
    let orientations = pyramid.orientations();
    if orientations.iter().any(Option::is_some) {
        let label = |orientation: Option<grana_volume::Orientation>| {
            orientation.map_or_else(
                || "unspecified".to_string(),
                |value| value.name().to_string(),
            )
        };
        output.push_str(&format!(
            "orientation x={} y={} z={}\n",
            label(orientations[0]),
            label(orientations[1]),
            label(orientations[2])
        ));
    }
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

fn project_summary(path: &Path) -> Result<String, String> {
    let store = SpillStore::temporary(SPILL_BUDGET)
        .map_err(|error| format!("failed to prepare the project store: {error}"))?;
    let cancel = Cancel::new();
    let project = Project::read(path, Arc::clone(&store), &cancel, &mut |_, _| {})
        .map_err(|error| error.to_string())?;
    let mut output = String::new();
    output.push_str("kind project\n");
    match &project.source {
        Source::File {
            name, path, series, ..
        } => {
            output.push_str(&format!(
                "source file {} series {}\n",
                path.display(),
                series
            ));
            output.push_str(&format!("name {name}\n"));
        }
        Source::Remote {
            name, url, series, ..
        } => {
            output.push_str(&format!("source remote {url} series {series}\n"));
            output.push_str(&format!("name {name}\n"));
        }
        Source::Synthetic { name } => {
            output.push_str("source synthetic\n");
            output.push_str(&format!("name {name}\n"));
        }
    }
    let shape = &project.shape;
    output.push_str(&format!(
        "extent {}x{}x{}\n",
        shape.extent[0], shape.extent[1], shape.extent[2]
    ));
    output.push_str(&format!(
        "spacing {}x{}x{}\n",
        number(shape.spacing[0]),
        number(shape.spacing[1]),
        number(shape.spacing[2])
    ));
    output.push_str(&format!("interval {}\n", number(shape.frame_interval)));
    output.push_str(&format!("calibration {:?}\n", shape.calibration));
    let scene = &project.scene;
    output.push_str(&format!("frame {}\n", scene.time()));
    if let Some(set) = scene.sets().first() {
        output.push_str(&format!("frames {}\n", set.frames().len()));
    }
    output.push_str(&format!(
        "channels {} derived {}\n",
        scene.channels().len(),
        scene.derived().len()
    ));
    for (index, channel) in scene.channels().iter().enumerate() {
        let window = channel.window();
        output.push_str(&format!(
            "channel {index} enabled={} window={}..{} opacity={} projection={:?}\n",
            channel.enabled(),
            number(window.min()),
            number(window.max()),
            number(channel.opacity()),
            channel.projection()
        ));
    }
    output.push_str(&format!("sets {}\n", scene.sets().len()));
    for (index, set) in scene.sets().iter().enumerate() {
        let objects: usize = set
            .frames()
            .iter()
            .flatten()
            .map(|frame| frame.objects())
            .sum();
        let tracks = set.tracks().map_or(0, |tracks| tracks.len());
        output.push_str(&format!(
            "set {index} {} \"{}\" kind={} objects={} tracks={}\n",
            set.key().as_str(),
            set.name(),
            set.kind().name(),
            objects,
            tracks
        ));
    }
    output.push_str(&format!("named_views {}\n", project.views.len()));
    for view in &project.views {
        output.push_str(&format!(
            "view \"{}\" frame {} image_width {}\n",
            view.name, view.time, view.view.export.image
        ));
    }
    output.push_str(&format!("figure panels {}\n", project.figure.panels.len()));
    output.push_str(&format!("localizations {}\n", project.localizations.len()));
    Ok(output)
}

fn batch_summary(path: &Path) -> Result<String, String> {
    let run = read_run(path)
        .map_err(|fault| fault.to_string())?
        .ok_or_else(|| format!("{} holds no run record", path.display()))?;
    let mut output = String::new();
    output.push_str("kind batch\n");
    output.push_str(&format!("build {}\n", run.build()));
    output.push_str(&format!("protocol {}\n", run.protocol()));
    output.push_str(&format!(
        "jobs {} project={} channels={}\n",
        run.jobs(),
        run.project(),
        run.channels()
    ));
    output.push_str(&format!("datasets {}\n", run.datasets().len()));
    output.push_str(&format!("artifacts {}\n", run.artifacts().len()));
    for name in run.artifacts() {
        output.push_str(&format!("artifact {name}\n"));
    }
    let mut tables = Vec::new();
    for (index, dataset) in run.datasets().iter().enumerate() {
        output.push_str(&format!(
            "dataset {index} \"{}\" group=\"{}\" status={} objects={} folder={}\n",
            dataset.title(),
            dataset.group(),
            dataset.status(),
            dataset.objects(),
            dataset.folder()
        ));
        if !dataset.detail().trim().is_empty() {
            output.push_str(&format!("detail {}\n", dataset.detail().trim()));
        }
        for quality in dataset.quality() {
            output.push_str(&quality_line(quality));
        }
        let folder = path.join(dataset.folder());
        if let Ok(Some(result)) = DatasetResult::read(&folder) {
            for artifact in result.artifacts() {
                if artifact.name().ends_with(".csv") {
                    tables.push(artifact.name().to_string());
                }
            }
        }
    }
    tables.sort();
    tables.dedup();
    if !tables.is_empty() {
        output.push_str(&format!("tables {}\n", tables.join(", ")));
    }
    Ok(output)
}

fn result_summary(path: &Path) -> Result<String, String> {
    let result = DatasetResult::read(path)?
        .ok_or_else(|| format!("{} holds no result record", path.display()))?;
    let mut output = String::new();
    output.push_str("kind result\n");
    output.push_str(&format!("protocol {}\n", result.protocol()));
    output.push_str(&format!("build {}\n", result.build()));
    output.push_str(&format!("objects {}\n", result.objects()));
    if !result.detail().trim().is_empty() {
        output.push_str(&format!("detail {}\n", result.detail().trim()));
    }
    let voxel = result.voxel();
    output.push_str(&format!(
        "voxel {}x{}x{}\n",
        number(voxel[0]),
        number(voxel[1]),
        number(voxel[2])
    ));
    output.push_str(&format!("calibration {}\n", result.calibration()));
    output.push_str(&format!("bytes {}\n", result.bytes()));
    for quality in result.quality() {
        output.push_str(&quality_line(quality));
    }
    output.push_str(&format!("artifacts {}\n", result.artifacts().len()));
    for artifact in result.artifacts() {
        output.push_str(&format!(
            "artifact {} {}\n",
            artifact.name(),
            artifact.bytes()
        ));
    }
    Ok(output)
}

fn quality_line(quality: &grana_pipeline::Quality) -> String {
    let mut parts = Vec::new();
    for (metric, value) in quality.metrics.iter().zip(&quality.values) {
        let Some(value) = value else {
            continue;
        };
        let text = match value.deviation() {
            Some(deviation) => format!(
                "{}={}±{}",
                metric.key(),
                grana_measure::format::significant(value.mean(), 6),
                grana_measure::format::significant(deviation, 6)
            ),
            None => format!(
                "{}={}",
                metric.key(),
                grana_measure::format::significant(value.mean(), 6)
            ),
        };
        parts.push(text);
    }
    format!(
        "quality {} \"{}\" kind={} objects={} {}\n",
        quality.key,
        quality.name,
        quality.kind,
        quality.objects,
        parts.join(" ")
    )
}

fn csv_summary(path: &Path) -> Result<String, String> {
    let table = table::TableData::load(path)?;
    let mut output = String::new();
    output.push_str("kind table\n");
    output.push_str(&format!("columns {}\n", table.columns.len()));
    output.push_str(&format!("rows {}\n", table.rows.len()));
    for (index, column) in table.columns.iter().enumerate() {
        output.push_str(&format!("column {index} {column}\n"));
    }
    Ok(output)
}
