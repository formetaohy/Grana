use std::collections::BTreeMap;

use crate::comparison::comparison_of;
use crate::quality::Quality;

pub struct PlateSample {
    pub plate: String,
    pub well: String,
    pub row: usize,
    pub column: usize,
    pub field: usize,
    pub dataset: String,
    pub status: String,
    pub quality: Vec<Quality>,
}

#[derive(Clone, Copy)]
struct Position {
    row: usize,
    column: usize,
}

#[derive(Clone, Default)]
struct Counts {
    fields: usize,
    ok: usize,
    resumed: usize,
    failed: usize,
}

pub fn table(samples: &[PlateSample]) -> Option<String> {
    if samples.is_empty() {
        return None;
    }
    let mut positions = BTreeMap::<(String, String), Position>::new();
    let mut counts = BTreeMap::<(String, String), Counts>::new();
    for sample in samples {
        let key = (sample.plate.clone(), sample.well.clone());
        positions.entry(key.clone()).or_insert(Position {
            row: sample.row,
            column: sample.column,
        });
        let entry = counts.entry(key).or_default();
        entry.fields += 1;
        match sample.status.as_str() {
            "ok" => entry.ok += 1,
            "resumed" => entry.resumed += 1,
            "failed" | "cancelled" => entry.failed += 1,
            _ => {}
        }
    }
    let mut grouped = Vec::new();
    for sample in samples {
        for quality in &sample.quality {
            let mut quality = quality.clone();
            quality.group = format!("{}\u{1f}{}", sample.plate, sample.well);
            quality.dataset = sample.dataset.clone();
            grouped.push(quality);
        }
    }
    let report = comparison_of(grouped.iter());
    let mut fields = vec![
        "plate", "well", "row", "column", "set_key", "set", "kind", "fields", "ok", "resumed",
        "failed", "images", "objects",
    ];
    let means = report
        .metrics
        .iter()
        .map(|metric| format!("{}_mean", metric.header()))
        .collect::<Vec<_>>();
    let deviations = report
        .metrics
        .iter()
        .map(|metric| format!("{}_std", metric.header()))
        .collect::<Vec<_>>();
    fields.extend(means.iter().map(String::as_str));
    fields.extend(deviations.iter().map(String::as_str));
    let mut lines = vec![grana_measure::csv::line(&fields)];
    for row in &report.groups {
        let Some((plate, well)) = row.group.split_once('\u{1f}') else {
            continue;
        };
        let key = (plate.to_string(), well.to_string());
        let Some(position) = positions.get(&key) else {
            continue;
        };
        let count = counts.get(&key).cloned().unwrap_or_default();
        let mut values = vec![
            plate.to_string(),
            well.to_string(),
            position.row.to_string(),
            position.column.to_string(),
            row.key.clone(),
            row.name.clone(),
            row.kind.clone(),
            count.fields.to_string(),
            count.ok.to_string(),
            count.resumed.to_string(),
            count.failed.to_string(),
            row.images.to_string(),
            row.objects.to_string(),
        ];
        for (index, metric) in report.metrics.iter().enumerate() {
            values.push(grana_measure::optional(row.value(index), metric.decimals()));
        }
        for (index, metric) in report.metrics.iter().enumerate() {
            values.push(grana_measure::optional(
                row.deviation(index),
                metric.decimals(),
            ));
        }
        let cells = values.iter().map(String::as_str).collect::<Vec<_>>();
        lines.push(grana_measure::csv::line(&cells));
    }
    Some(lines.concat())
}
