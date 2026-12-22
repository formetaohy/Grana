use std::path::Path;

use grana_pipeline::{DatasetResult, read_run};

use crate::format::Table;

pub(super) fn batch(path: &Path) -> Result<String, String> {
    let run = read_run(path)
        .map_err(|fault| fault.to_string())?
        .ok_or_else(|| format!("{} holds no run record", path.display()))?;
    let mut output = format!("batch {}\n", path.display());
    output.push_str(&format!(
        "  protocol {}, build {}, jobs {}, project {}, channels {}\n",
        run.protocol(),
        run.build(),
        run.jobs(),
        crate::format::on_off(run.project()),
        crate::format::on_off(run.channels())
    ));
    let artifacts = match run.artifacts().is_empty() {
        true => "none".to_string(),
        false => run.artifacts().join(", "),
    };
    output.push_str(&format!(
        "  {}, artifacts {}\n",
        crate::format::noun(run.datasets().len(), "dataset"),
        artifacts
    ));
    let plate_fields = run
        .datasets()
        .iter()
        .filter(|dataset| dataset.well().is_some())
        .count();
    if plate_fields > 0 {
        let report = run.plate_report();
        let total = match report.total_fields {
            0 => plate_fields,
            total => total,
        };
        output.push_str(&format!(
            "  plate layout {}, selection {}, fields {}/{total}\n",
            report.layout.label(),
            report.scope(),
            plate_fields
        ));
    }
    let mapped = run
        .datasets()
        .iter()
        .any(|dataset| dataset.well().is_some());
    let mut table = match mapped {
        true => Table::new(&[
            "#", "dataset", "group", "well", "row", "column", "field", "status", "objects",
            "folder",
        ]),
        false => Table::new(&["#", "dataset", "group", "status", "objects", "folder"]),
    };
    let mut notes = String::new();
    let mut tables = Vec::new();
    for (index, dataset) in run.datasets().iter().enumerate() {
        let mut row = vec![
            index.to_string(),
            dataset.title().to_string(),
            dataset.group().to_string(),
        ];
        if mapped {
            match dataset.well() {
                Some(well) => {
                    row.push(well.label().to_string());
                    row.push(well.row().to_string());
                    row.push(well.column().to_string());
                    row.push(well.field().to_string());
                }
                None => row.extend(std::iter::repeat_n("-".to_string(), 4)),
            }
        }
        row.push(dataset.status().to_string());
        row.push(dataset.objects().to_string());
        row.push(dataset.folder().to_string());
        table.push(row);
        if !dataset.detail().trim().is_empty() {
            notes.push_str(&format!(
                "  detail {}: {}\n",
                dataset.title(),
                dataset.detail().trim()
            ));
        }
        for quality in dataset.quality() {
            notes.push_str(&format!("  {}\n", quality_line(quality)));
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
    if !table.is_empty() {
        output.push_str("  datasets\n");
        output.push_str(&table.render_indented("    "));
    }
    output.push_str(&notes);
    tables.sort();
    tables.dedup();
    if !tables.is_empty() {
        output.push_str(&format!("  tables {}\n", tables.join(", ")));
    }
    Ok(output)
}

pub(super) fn result(path: &Path) -> Result<String, String> {
    let result = DatasetResult::read(path)?
        .ok_or_else(|| format!("{} holds no result record", path.display()))?;
    let mut output = format!("result {}\n", path.display());
    output.push_str(&format!(
        "  protocol {}, build {}\n",
        result.protocol(),
        result.build()
    ));
    output.push_str(&format!("  {} objects\n", result.objects()));
    if let Some(well) = result.well() {
        output.push_str(&format!(
            "  plate {}, well {}, row {}, column {}, field {}\n",
            result.group().unwrap_or_default(),
            well.label(),
            well.row(),
            well.column(),
            well.field()
        ));
    }
    if !result.detail().trim().is_empty() {
        output.push_str(&format!("  detail {}\n", result.detail().trim()));
    }
    let voxel = result.voxel();
    output.push_str(&format!(
        "  voxel {}x{}x{}, {} calibration, {}\n",
        number(voxel[0]),
        number(voxel[1]),
        number(voxel[2]),
        result.calibration(),
        crate::format::bytes(result.bytes())
    ));
    for quality in result.quality() {
        output.push_str(&format!("  {}\n", quality_line(quality)));
    }
    output.push_str(&format!("  artifacts {}\n", result.artifacts().len()));
    if !result.artifacts().is_empty() {
        let mut table = Table::new(&["name", "bytes"]);
        for artifact in result.artifacts() {
            table.push([
                artifact.name().to_string(),
                crate::format::bytes(artifact.bytes()),
            ]);
        }
        output.push_str(&table.render_indented("    "));
    }
    Ok(output)
}

fn number(value: f32) -> String {
    value.to_string()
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
        let mean = grana_measure::format::significant(value.mean(), 6);
        match value.deviation() {
            Some(deviation) => parts.push(format!(
                "{} {} +- {}",
                metric.key(),
                mean,
                grana_measure::format::significant(deviation, 6)
            )),
            None => parts.push(format!("{} {mean}", metric.key())),
        }
    }
    let tail = match parts.is_empty() {
        true => String::new(),
        false => format!(", {}", parts.join(", ")),
    };
    format!(
        "quality \"{}\" ({}, {}): {} objects{tail}",
        quality.name, quality.key, quality.kind, quality.objects
    )
}
