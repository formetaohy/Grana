impl std::hash::Hash for ComparisonSample {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.dataset.hash(state);
        self.objects.hash(state);
        self.values.hash(state);
        for (time, frames) in &self.frames {
            time.hash(state);
            frames.hash(state);
        }
    }
}

impl std::hash::Hash for ComparisonFrame {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.mean.to_bits().hash(state);
        self.lower.map(f64::to_bits).hash(state);
        self.upper.map(f64::to_bits).hash(state);
        self.images.hash(state);
    }
}

impl std::hash::Hash for Comparison {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.group.hash(state);
        self.key.hash(state);
        self.name.hash(state);
        self.kind.hash(state);
        self.images.hash(state);
        self.objects.hash(state);
        for value in &self.means {
            value.map(f64::to_bits).hash(state);
        }
        for value in &self.deviations {
            value.map(f64::to_bits).hash(state);
        }
        self.samples.hash(state);
        for frames in &self.frames {
            frames.hash(state);
        }
    }
}

use std::collections::BTreeMap;

use grana_measure::{Sample, Unit};

use crate::interaction::{self, Interaction};
use crate::quality::{FrameValue, Metric, Quality, Summary};
use crate::significance::{self, Significance};

#[derive(Clone, Debug)]
pub struct ComparisonSample {
    pub dataset: String,
    pub objects: usize,
    pub values: Vec<Option<Summary>>,
    pub frames: BTreeMap<u32, Vec<Option<FrameValue>>>,
}

#[derive(Clone, Copy, Debug)]
pub struct ComparisonFrame {
    pub mean: f64,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    pub images: usize,
}

#[derive(Clone, Debug)]
pub struct Comparison {
    pub group: String,
    pub key: String,
    pub name: String,
    pub kind: String,
    pub images: usize,
    pub objects: usize,
    pub means: Vec<Option<f64>>,
    pub deviations: Vec<Option<f64>>,
    pub samples: Vec<ComparisonSample>,
    pub frames: Vec<Vec<Option<ComparisonFrame>>>,
}

impl Comparison {
    pub fn value(&self, index: usize) -> Option<f64> {
        self.means.get(index).copied().flatten()
    }

    pub fn deviation(&self, index: usize) -> Option<f64> {
        self.deviations.get(index).copied().flatten()
    }
}

#[derive(Clone, Debug)]
pub struct ComparisonReport {
    pub metrics: Vec<Metric>,
    pub groups: Vec<Comparison>,
    pub tests: Vec<Significance>,
    pub interactions: Vec<Interaction>,
}

pub fn comparison<'a>(qualities: impl Iterator<Item = &'a Quality>) -> (ComparisonReport, String) {
    let report = comparison_of(qualities);
    let mut lines = vec![header(&report.metrics)];
    for row in &report.groups {
        lines.push(line(&report.metrics, row));
    }
    (report, lines.concat())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub first: String,
    pub second: String,
    pub units: Vec<Unit>,
}

fn same_route(quality: &Quality, other: &Quality) -> bool {
    quality.group == other.group && quality.key == other.key && quality.kind == other.kind
}

fn clashing(first: &Quality, second: &Quality, key: &str) -> Option<Unit> {
    let metric = first.metrics.iter().find(|held| held.key() == key)?;
    let other = second.metrics.iter().find(|held| held.key() == key)?;
    (other.unit() != metric.unit()).then(|| other.unit())
}

pub fn conflicts(qualities: &[&Quality]) -> Vec<Conflict> {
    let mut found: Vec<Conflict> = Vec::new();
    for first in qualities {
        for second in qualities {
            if first.dataset >= second.dataset || !same_route(first, second) {
                continue;
            }
            let units = first
                .metrics
                .iter()
                .filter_map(|metric| clashing(first, second, metric.key()))
                .fold(Vec::new(), |mut held, unit| {
                    if !held.contains(&unit) {
                        held.push(unit);
                    }
                    held
                });
            if units.is_empty() {
                continue;
            }
            found.push(Conflict {
                first: first.dataset.clone(),
                second: second.dataset.clone(),
                units,
            });
        }
    }
    found
}

pub(crate) fn blocked_keys(qualities: &[&Quality]) -> std::collections::HashSet<String> {
    let mut blocked = std::collections::HashSet::new();
    for first in qualities {
        for second in qualities {
            if first.dataset >= second.dataset || !same_route(first, second) {
                continue;
            }
            for metric in &first.metrics {
                if clashing(first, second, metric.key()).is_some() {
                    blocked.insert(metric.key().to_string());
                }
            }
        }
    }
    blocked
}

pub fn comparison_of<'a>(qualities: impl Iterator<Item = &'a Quality>) -> ComparisonReport {
    let qualities = qualities.collect::<Vec<_>>();
    let blocked = blocked_keys(&qualities);
    let metrics = union(&qualities)
        .into_iter()
        .filter(|metric| !blocked.contains(metric.key()))
        .collect::<Vec<_>>();
    let groups = comparison_of_metrics(&qualities, &metrics);
    let tests = significance::all(&metrics, &groups);
    let interactions = interaction::all(&metrics, &groups);
    ComparisonReport {
        metrics,
        groups,
        tests,
        interactions,
    }
}

fn union(qualities: &[&Quality]) -> Vec<Metric> {
    let mut metrics = Vec::new();
    for quality in qualities {
        for metric in &quality.metrics {
            if !metrics.contains(metric) {
                metrics.push(metric.clone());
            }
        }
    }
    metrics
}

fn comparison_of_metrics(qualities: &[&Quality], metrics: &[Metric]) -> Vec<Comparison> {
    let mut buckets = BTreeMap::<(String, String, String), Vec<&Quality>>::new();
    for quality in qualities {
        buckets
            .entry((
                quality.group.clone(),
                quality.key.clone(),
                quality.kind.clone(),
            ))
            .or_default()
            .push(quality);
    }
    let mut compared = Vec::with_capacity(buckets.len());
    for ((group, key, kind), bucket) in buckets {
        let summaries = metrics
            .iter()
            .map(|metric| {
                bucket
                    .iter()
                    .filter_map(|quality| metric_summary(quality, metric))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let means = summaries
            .iter()
            .map(|summaries| pooled(summaries).0)
            .collect::<Vec<_>>();
        let deviations = summaries
            .iter()
            .map(|summaries| pooled(summaries).1)
            .collect::<Vec<_>>();
        let samples = bucket
            .iter()
            .map(|quality| sample_of(quality, metrics))
            .collect::<Vec<_>>();
        compared.push(Comparison {
            group,
            key,
            name: bucket
                .last()
                .map(|quality| quality.name.clone())
                .unwrap_or_default(),
            kind,
            images: bucket.len(),
            objects: bucket.iter().map(|quality| quality.objects).sum(),
            means,
            deviations,
            frames: frames_of(&samples, metrics.len()),
            samples,
        });
    }
    compared
}

fn metric_summary(quality: &Quality, metric: &Metric) -> Option<Summary> {
    let index = quality.metrics.iter().position(|other| other == metric)?;
    quality.values.get(index).copied().flatten()
}

fn sample_of(quality: &Quality, metrics: &[Metric]) -> ComparisonSample {
    let values = metrics
        .iter()
        .map(|metric| metric_summary(quality, metric))
        .collect::<Vec<_>>();
    let frames = quality
        .frames
        .iter()
        .map(|frame| {
            let values = metrics
                .iter()
                .map(|metric| {
                    let index = quality.metrics.iter().position(|other| other == metric)?;
                    frame.values.get(index).copied().flatten()
                })
                .collect::<Vec<_>>();
            (frame.time, values)
        })
        .collect::<BTreeMap<_, _>>();
    ComparisonSample {
        dataset: quality.dataset.clone(),
        objects: quality.objects,
        values,
        frames,
    }
}

fn pooled(summaries: &[Summary]) -> (Option<f64>, Option<f64>) {
    let total = summaries
        .iter()
        .map(|summary| summary.objects())
        .sum::<usize>();
    if total == 0 {
        return (None, None);
    }
    let mean = summaries
        .iter()
        .map(|summary| summary.objects() as f64 * summary.mean())
        .sum::<f64>()
        / total as f64;
    let deviation = (total > 1).then(|| {
        let within = summaries
            .iter()
            .filter_map(|summary| {
                summary
                    .deviation()
                    .map(|deviation| (summary.objects() - 1) as f64 * deviation * deviation)
            })
            .sum::<f64>();
        let between = summaries
            .iter()
            .map(|summary| {
                let offset = summary.mean() - mean;
                summary.objects() as f64 * offset * offset
            })
            .sum::<f64>();
        ((within + between) / (total - 1) as f64).max(0.0).sqrt()
    });
    (Some(mean), deviation)
}

fn frames_of(samples: &[ComparisonSample], metrics: usize) -> Vec<Vec<Option<ComparisonFrame>>> {
    let span = samples
        .iter()
        .flat_map(|sample| sample.frames.keys())
        .max()
        .map_or(0, |time| time + 1) as usize;
    let mut frames = vec![vec![None; metrics]; span];
    for (index, frame) in frames.iter_mut().enumerate() {
        for (metric, slot) in frame.iter_mut().enumerate() {
            let pooled = samples
                .iter()
                .filter_map(|sample| {
                    let value = sample
                        .frames
                        .get(&(index as u32))
                        .and_then(|values| values.get(metric))
                        .copied()
                        .flatten()?;
                    Some(value.mean)
                })
                .collect::<Vec<_>>();
            if pooled.is_empty() {
                continue;
            }
            let mean = pooled.iter().sum::<f64>() / pooled.len() as f64;
            let interval = Sample::of(&pooled).and_then(|sample| sample.mean_interval(0.95));
            *slot = Some(ComparisonFrame {
                mean,
                lower: interval.map(|interval| interval.0),
                upper: interval.map(|interval| interval.1),
                images: pooled.len(),
            });
        }
    }
    frames
}

pub fn comparison_frames(metrics: &[Metric], comparison: &[Comparison]) -> String {
    let mut fields = vec![
        "group", "set_key", "set", "kind", "metric", "frame", "images",
    ];
    fields.extend(["value", "lower", "upper"]);
    let mut lines = vec![grana_measure::csv::line(&fields)];
    for row in comparison {
        for (index, metric) in metrics.iter().enumerate() {
            for (time, frame) in row.frames.iter().enumerate() {
                let Some(frame) = frame.get(index).copied().flatten() else {
                    continue;
                };
                let bound = |value: Option<f64>| {
                    value.map_or_else(String::new, |held| {
                        format!("{held:.decimals$}", decimals = metric.decimals())
                    })
                };
                let values = [
                    format!("{:.decimals$}", frame.mean, decimals = metric.decimals()),
                    bound(frame.lower),
                    bound(frame.upper),
                ];
                lines.push(grana_measure::csv::line(&[
                    row.group.as_str(),
                    row.key.as_str(),
                    row.name.as_str(),
                    row.kind.as_str(),
                    &metric.header(),
                    &time.to_string(),
                    &frame.images.to_string(),
                    values[0].as_str(),
                    values[1].as_str(),
                    values[2].as_str(),
                ]));
            }
        }
    }
    lines.concat()
}

pub fn samples(metrics: &[Metric], comparison: &[Comparison]) -> String {
    let mut fields = ["group", "set_key", "set", "kind", "dataset", "objects"]
        .iter()
        .map(|value| (*value).to_string())
        .collect::<Vec<_>>();
    let mut selected = Vec::new();
    for (index, metric) in metrics.iter().enumerate() {
        let header = metric.header();
        if !fields.contains(&header) {
            fields.push(header);
            selected.push(index);
        }
    }
    let mut lines = vec![grana_measure::csv::line(
        &fields.iter().map(String::as_str).collect::<Vec<_>>(),
    )];
    for row in comparison {
        for sample in &row.samples {
            let mut values = [
                row.group.as_str(),
                row.key.as_str(),
                row.name.as_str(),
                row.kind.as_str(),
                sample.dataset.as_str(),
            ]
            .iter()
            .map(|value| (*value).to_string())
            .collect::<Vec<_>>();
            values.push(sample.objects.to_string());
            for &index in &selected {
                let metric = &metrics[index];
                values.push(grana_measure::optional(
                    sample
                        .values
                        .get(index)
                        .copied()
                        .flatten()
                        .map(Summary::mean),
                    metric.decimals(),
                ));
            }
            lines.push(grana_measure::csv::line(
                &values.iter().map(String::as_str).collect::<Vec<_>>(),
            ));
        }
    }
    lines.concat()
}

fn header(metrics: &[Metric]) -> String {
    let mut fields = vec!["group", "set_key", "set", "kind", "images", "objects"];
    let means = metrics
        .iter()
        .map(|metric| format!("{}_mean", metric.header()))
        .collect::<Vec<_>>();
    let deviations = metrics
        .iter()
        .map(|metric| format!("{}_std", metric.header()))
        .collect::<Vec<_>>();
    fields.extend(means.iter().map(String::as_str));
    fields.extend(deviations.iter().map(String::as_str));
    grana_measure::csv::line(&fields)
}

fn line(metrics: &[Metric], comparison: &Comparison) -> String {
    let mut fields = vec![
        comparison.group.clone(),
        comparison.key.clone(),
        comparison.name.clone(),
        comparison.kind.clone(),
        comparison.images.to_string(),
        comparison.objects.to_string(),
    ];
    let means = metrics
        .iter()
        .enumerate()
        .map(|(index, metric)| grana_measure::optional(comparison.value(index), metric.decimals()))
        .collect::<Vec<_>>();
    let deviations = metrics
        .iter()
        .enumerate()
        .map(|(index, metric)| {
            grana_measure::optional(comparison.deviation(index), metric.decimals())
        })
        .collect::<Vec<_>>();
    fields.extend(means);
    fields.extend(deviations);
    grana_measure::csv::line(&fields.iter().map(String::as_str).collect::<Vec<_>>())
}

pub(crate) fn pairs(groups: &[Comparison]) -> Vec<(&Comparison, &Comparison)> {
    let mut buckets = BTreeMap::<(&str, &str), Vec<&Comparison>>::new();
    for row in groups {
        buckets
            .entry((row.key.as_str(), row.kind.as_str()))
            .or_default()
            .push(row);
    }
    let mut pairs = Vec::new();
    for mut bucket in buckets.into_values() {
        bucket.sort_by(|left, right| left.group.cmp(&right.group));
        for (index, first) in bucket.iter().enumerate() {
            for second in &bucket[index + 1..] {
                pairs.push((*first, *second));
            }
        }
    }
    pairs
}
