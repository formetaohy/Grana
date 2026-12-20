use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_pipeline::{DatasetResult, read_run};
use grana_project::{Project, Source};
use grana_store::{SPILL_BUDGET, SpillStore};
use grana_sync::Cancel;

use crate::table;

pub(crate) fn describe(
    input: &str,
    series: Option<usize>,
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
    if series.is_none() && group.is_none() && selection.is_empty() {
        let source = if input.starts_with("s3://")
            || input.starts_with("http://")
            || input.starts_with("https://")
        {
            grana_image::Source::remote_series(input.to_string(), 0)
        } else {
            grana_image::Source::file_series(PathBuf::from(input), 0)
        };
        if let Some(plate) = grana_image::plate(&source).map_err(|error| error.to_string())? {
            return plate_summary(&plate);
        }
    }
    dataset(input, series.unwrap_or(0), group, selection)
}

fn quoted(value: &str) -> String {
    if value.chars().any(char::is_whitespace) || value.contains('"') {
        format!("\"{}\"", value.replace('"', "'"))
    } else {
        value.to_string()
    }
}

pub(crate) fn plate_line(plate: &grana_image::Plate) -> String {
    let mut line = String::from("plate");
    if let Some(id) = plate.id() {
        line.push_str(&format!(" id={}", quoted(id)));
    }
    line.push_str(&format!(" name={}", quoted(plate.name())));
    if let Some(kind) = plate.plate_type() {
        line.push_str(&format!(" type={}", quoted(kind)));
    }
    line.push_str(&format!(
        " rows={} columns={} wells={} fields={}",
        plate.rows(),
        plate.columns(),
        plate.wells().len(),
        plate.len()
    ));
    if plate.planes_expected() > 0 {
        line.push_str(&format!(" planes={}", plate.planes_expected()));
        if plate.planes_absent() > 0 {
            line.push_str(&format!(" absent={}", plate.planes_absent()));
        }
        if plate.planes_missing() > 0 {
            line.push_str(&format!(" missing={}", plate.planes_missing()));
        }
    }
    line.push_str(&format!(" complete={}", plate.complete()));
    line
}

fn plate_summary(plate: &grana_image::Plate) -> Result<String, String> {
    let mut output = format!(
        "{} {}\n{}\n",
        plate.format(),
        plate.name(),
        plate_line(plate)
    );
    if !plate.is_empty() {
        let source = plate.field_source(0).map_err(|error| error.to_string())?;
        let image = grana_image::Image::open(&source).map_err(|error| error.to_string())?;
        image_summary(&mut output, &image);
    }
    for well in plate.wells() {
        let missing = match well.planes_missing() {
            0 => String::new(),
            count => format!(" missing={count}"),
        };
        output.push_str(&format!(
            "well {} fields={}{missing}\n",
            well.label(),
            well.fields().len()
        ));
    }
    for field in plate.fields() {
        output.push_str(&format!("field {} {}\n", field.series(), field.name()));
    }
    Ok(output)
}

fn image_summary(output: &mut String, image: &grana_image::Image) {
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let frames = pyramid.frame_count();
    let interval = pyramid.frame_interval();
    let dt = match frames > 1 {
        true => format!(" dt={}", number(interval)),
        false => String::new(),
    };
    output.push_str(&format!(
        "size={}x{}x{} frames={frames}{dt}\nspacing={}x{}x{}\nlevels={}/{}\n",
        extent.x(),
        extent.y(),
        extent.z(),
        number(spacing.x()),
        number(spacing.y()),
        number(spacing.z()),
        pyramid.level_count(),
        pyramid.stored(),
    ));
    let orientations = pyramid.orientations();
    if orientations.iter().any(Option::is_some) {
        let label = |orientation: Option<grana_volume::Orientation>| {
            orientation.map_or_else(|| "-".to_string(), |value| value.name().to_string())
        };
        output.push_str(&format!(
            "orientation x={} y={} z={}\n",
            label(orientations[0]),
            label(orientations[1]),
            label(orientations[2])
        ));
    }
    let channels = pyramid.channels();
    output.push_str(&format!("channels={}\n", channels.len()));
    for (index, channel) in channels.iter().enumerate() {
        let labels = channel
            .labels()
            .map(|labels| format!(" labels={labels}"))
            .unwrap_or_default();
        output.push_str(&format!(
            "channel {index} {} {:?}{labels}\n",
            channel.name(),
            channel.format()
        ));
    }
}

fn number(value: f32) -> String {
    value.to_string()
}

fn names(values: &[String]) -> String {
    match values.is_empty() {
        true => "-".to_string(),
        false => values.join(","),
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
            || "-".to_string(),
            |(rows, columns)| format!("{rows}x{columns}"),
        );
        output.push_str(&format!(
            "spatial table {} rows={} vars={} x={} obs={} var={} layers={} obsm={} uns={} bytes={}\n",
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
                "notice table {} bytes={} limit={SPATIAL_TABLE_MEMORY_HINT}; use --columns/--limit\n",
                table.name(),
                table.estimated_bytes()
            ));
        }
    }
    for notice in inventory.notices() {
        output.push_str(&format!("notice {notice}\n"));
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
    let spatial = inventory.as_ref().map(spatial_summary).unwrap_or_default();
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
                return Ok(format!("spatialdata\n{spatial}"));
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
            "series {}/{}\n",
            image.selected() + 1,
            image.series().len()
        ));
    }
    image_summary(&mut output, &image);
    if let Some(scene) = image.scene_info() {
        for line in scene.lines() {
            output.push_str(&format!("{line}\n"));
        }
    }
    output.push_str(&spatial);
    Ok(output)
}

fn project_summary(path: &Path) -> Result<String, String> {
    let store = SpillStore::temporary(SPILL_BUDGET)
        .map_err(|error| format!("failed to prepare the project store: {error}"))?;
    let cancel = Cancel::new();
    let project = Project::read(path, Arc::clone(&store), &cancel, &mut |_, _| {})
        .map_err(|error| error.to_string())?;
    let (name, source) = match &project.source {
        Source::File {
            name, path, series, ..
        } => (
            name.as_str(),
            format!("source file {} series={series}", path.display()),
        ),
        Source::Remote {
            name, url, series, ..
        } => (
            name.as_str(),
            format!("source remote {url} series={series}"),
        ),
        Source::Synthetic { name } => (name.as_str(), "source synthetic".to_string()),
    };
    let mut output = format!("project {name}\n{source}\n");
    let shape = &project.shape;
    output.push_str(&format!(
        "size={}x{}x{} spacing={}x{}x{} dt={} cal={}\n",
        shape.extent[0],
        shape.extent[1],
        shape.extent[2],
        number(shape.spacing[0]),
        number(shape.spacing[1]),
        number(shape.spacing[2]),
        number(shape.frame_interval),
        format!("{:?}", shape.calibration).to_lowercase()
    ));
    let scene = &project.scene;
    let frames = scene.sets().first().map_or(0, |set| set.frames().len());
    output.push_str(&format!(
        "time={} frames={frames} channels={} derived={}\n",
        scene.time(),
        scene.channels().len(),
        scene.derived().len()
    ));
    for (index, channel) in scene.channels().iter().enumerate() {
        let window = channel.window();
        let state = match channel.enabled() {
            true => "on",
            false => "off",
        };
        output.push_str(&format!(
            "channel {index} {state} win={}..{} opacity={} proj={:?}\n",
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
            "set {index} {} \"{}\" kind={} objects={objects} tracks={tracks}\n",
            set.key().as_str(),
            set.name(),
            set.kind().name()
        ));
    }
    output.push_str(&format!(
        "views={} figure={} localizations={}\n",
        project.views.len(),
        project.figure.panels.len(),
        project.localizations.len()
    ));
    for view in &project.views {
        output.push_str(&format!(
            "view \"{}\" frame {} width {}\n",
            view.name, view.time, view.view.export.image
        ));
    }
    Ok(output)
}

fn batch_summary(path: &Path) -> Result<String, String> {
    let run = read_run(path)
        .map_err(|fault| fault.to_string())?
        .ok_or_else(|| format!("{} holds no run record", path.display()))?;
    let mut output = format!("build={} protocol={}\n", run.build(), run.protocol());
    output.push_str(&format!(
        "jobs={} project={} channels={}\n",
        run.jobs(),
        run.project(),
        run.channels()
    ));
    let artifacts = match run.artifacts().is_empty() {
        true => "-".to_string(),
        false => run.artifacts().join(","),
    };
    output.push_str(&format!(
        "datasets={} artifacts={} {artifacts}\n",
        run.datasets().len(),
        run.artifacts().len()
    ));
    let mut tables = Vec::new();
    for (index, dataset) in run.datasets().iter().enumerate() {
        let mapping = match dataset.well() {
            Some(well) => format!(
                " well={} row={} column={} field={}",
                well.label(),
                well.row(),
                well.column(),
                well.field()
            ),
            None => String::new(),
        };
        output.push_str(&format!(
            "dataset {index} \"{}\" group=\"{}\"{mapping} status={} objects={} folder={}\n",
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
        output.push_str(&format!("tables {}\n", tables.join(",")));
    }
    Ok(output)
}

fn result_summary(path: &Path) -> Result<String, String> {
    let result = DatasetResult::read(path)?
        .ok_or_else(|| format!("{} holds no result record", path.display()))?;
    let mut output = format!(
        "protocol={} build={}\nobjects={}\n",
        result.protocol(),
        result.build(),
        result.objects()
    );
    if let Some(well) = result.well() {
        output.push_str(&format!(
            "plate {} well {} row={} column={} field={}\n",
            result.group().unwrap_or_default(),
            well.label(),
            well.row(),
            well.column(),
            well.field()
        ));
    }
    if !result.detail().trim().is_empty() {
        output.push_str(&format!("detail {}\n", result.detail().trim()));
    }
    let voxel = result.voxel();
    output.push_str(&format!(
        "voxel={}x{}x{} cal={} bytes={}\n",
        number(voxel[0]),
        number(voxel[1]),
        number(voxel[2]),
        result.calibration(),
        result.bytes()
    ));
    for quality in result.quality() {
        output.push_str(&quality_line(quality));
    }
    output.push_str(&format!(
        "artifacts={} {}\n",
        result.artifacts().len(),
        result
            .artifacts()
            .iter()
            .map(|artifact| format!("{}:{}", artifact.name(), artifact.bytes()))
            .collect::<Vec<_>>()
            .join(",")
    ));
    Ok(output)
}

fn quality_line(quality: &grana_pipeline::Quality) -> String {
    let mut parts = Vec::new();
    for (metric, value) in quality.metrics.iter().zip(&quality.values) {
        if metric.key() == "objects" {
            continue;
        }
        let Some(value) = value else {
            continue;
        };
        let text = match value.deviation() {
            Some(deviation) => format!(
                "{}={}+-{}",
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
    let mut output = format!("rows={} cols={}\n", table.rows.len(), table.columns.len());
    for column in &table.columns {
        output.push_str(&format!("column {column}\n"));
    }
    Ok(output)
}
