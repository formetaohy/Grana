use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Better {
    Lower,
    Higher,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub better: Better,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchRun {
    pub label: String,
    #[serde(default, rename = "metric")]
    pub metrics: Vec<Metric>,
}

impl BenchRun {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            metrics: Vec::new(),
        }
    }

    pub fn lower(&mut self, name: &str, value: f64, unit: &str) {
        self.push(name, value, unit, Better::Lower);
    }

    pub fn higher(&mut self, name: &str, value: f64, unit: &str) {
        self.push(name, value, unit, Better::Higher);
    }

    fn push(&mut self, name: &str, value: f64, unit: &str, better: Better) {
        assert!(
            value.is_finite(),
            "a benchmark metric records a finite value"
        );
        self.metrics.push(Metric {
            name: name.to_string(),
            value,
            unit: unit.to_string(),
            better,
        });
    }

    pub fn metric(&self, name: &str) -> Option<&Metric> {
        self.metrics.iter().find(|metric| metric.name == name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchReport {
    pub kind: String,
    pub target: String,
    #[serde(default = "crate::baseline::machine_class")]
    pub machine: String,
    pub repeats: usize,
    #[serde(default, rename = "run")]
    pub runs: Vec<BenchRun>,
}

impl BenchReport {
    pub fn new(kind: impl Into<String>, target: impl Into<String>, repeats: usize) -> Self {
        Self {
            kind: kind.into(),
            target: target.into(),
            machine: crate::baseline::machine_class(),
            repeats,
            runs: Vec::new(),
        }
    }

    pub fn push(&mut self, run: BenchRun) {
        self.runs.push(run);
    }

    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|error| error.to_string())
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| error.to_string())
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        Self::from_toml(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let text = self.to_toml()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, text)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }
}

pub struct Comparison {
    lines: Vec<String>,
    regressions: usize,
    compared: usize,
}

impl Comparison {
    pub(crate) fn assembled(lines: Vec<String>, regressions: usize, compared: usize) -> Self {
        Self {
            lines,
            regressions,
            compared,
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn regressions(&self) -> usize {
        self.regressions
    }

    pub fn compared(&self) -> usize {
        self.compared
    }

    pub fn ok(&self) -> bool {
        self.regressions == 0
    }
}

fn percent(value: f64) -> String {
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "+inf%".to_string()
        } else {
            "-inf%".to_string()
        };
    }
    format!("{:+.2}%", value * 100.0)
}

fn regression(baseline: f64, candidate: f64, better: Better, tolerance: f64) -> bool {
    match better {
        Better::Lower => {
            if candidate <= baseline {
                return false;
            }
            baseline == 0.0 || (candidate - baseline) / baseline.abs() > tolerance
        }
        Better::Higher => {
            if candidate >= baseline {
                return false;
            }
            baseline == 0.0 || (baseline - candidate) / baseline.abs() > tolerance
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThresholdCheck {
    pub kind: String,
    #[serde(default)]
    pub label: Option<String>,
    pub metric: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thresholds {
    #[serde(default, rename = "check")]
    pub checks: Vec<ThresholdCheck>,
}

impl Thresholds {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        toml::from_str(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))
    }
}

pub fn check(report: &BenchReport, thresholds: &Thresholds) -> Result<Comparison, String> {
    let matching = thresholds
        .checks
        .iter()
        .filter(|check| check.kind == report.kind)
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return Err(format!(
            "the thresholds hold no check for a {} benchmark",
            report.kind
        ));
    }
    let mut lines = Vec::new();
    let mut violations = 0usize;
    let mut checked = 0usize;
    for check in matching {
        if check.min.is_none() && check.max.is_none() {
            return Err(format!(
                "the threshold for {} {} bounds nothing",
                check.kind, check.metric
            ));
        }
        let runs = report
            .runs
            .iter()
            .filter(|run| check.label.as_ref().is_none_or(|label| label == &run.label))
            .collect::<Vec<_>>();
        if runs.is_empty() {
            return Err(format!(
                "the report holds no run matching {}",
                check.label.as_deref().unwrap_or("*")
            ));
        }
        for run in runs {
            let Some(metric) = run.metric(&check.metric) else {
                if check.optional {
                    lines.push(format!(
                        "skipped {} {} {} absent",
                        report.kind, run.label, check.metric
                    ));
                    continue;
                }
                return Err(format!(
                    "the {} run {} holds no metric {}",
                    report.kind, run.label, check.metric
                ));
            };
            checked += 1;
            let below = check.min.is_some_and(|minimum| metric.value < minimum);
            let above = check.max.is_some_and(|maximum| metric.value > maximum);
            let bounds = match (check.min, check.max) {
                (Some(minimum), Some(maximum)) => format!("[{minimum}, {maximum}]"),
                (Some(minimum), None) => format!(">= {minimum}"),
                (None, Some(maximum)) => format!("<= {maximum}"),
                (None, None) => unreachable!("a threshold bounds at least one side"),
            };
            if below || above {
                violations += 1;
                lines.push(format!(
                    "violation {} {} {}={:.4} expected {bounds}",
                    report.kind, run.label, check.metric, metric.value
                ));
            } else {
                lines.push(format!(
                    "ok {} {} {}={:.4} within {bounds}",
                    report.kind, run.label, check.metric, metric.value
                ));
            }
        }
    }
    lines.push(format!(
        "checked {checked} thresholds: {violations} violations"
    ));
    Ok(Comparison {
        lines,
        regressions: violations,
        compared: checked,
    })
}

pub fn compare(
    baseline: &BenchReport,
    candidate: &BenchReport,
    tolerance: f64,
) -> Result<Comparison, String> {
    if !tolerance.is_finite() || tolerance < 0.0 {
        return Err("the tolerance is a non-negative fraction such as 0.1".to_string());
    }
    if baseline.kind != candidate.kind {
        return Err(format!(
            "the baseline benchmarks {} and the candidate benchmarks {}",
            baseline.kind, candidate.kind
        ));
    }
    if candidate.runs.is_empty() {
        return Err("the candidate report holds no run".to_string());
    }
    let mut lines = Vec::new();
    let mut regressions = 0usize;
    let mut compared = 0usize;
    for run in &candidate.runs {
        let Some(reference) = baseline.runs.iter().find(|held| held.label == run.label) else {
            return Err(format!("the baseline holds no run labeled {}", run.label));
        };
        for metric in &run.metrics {
            let Some(held) = reference.metric(&metric.name) else {
                lines.push(format!(
                    "new {} {} {}={:.4}",
                    candidate.kind, run.label, metric.name, metric.value
                ));
                continue;
            };
            if held.better != metric.better {
                return Err(format!(
                    "the metric {} changed direction between the baseline and the candidate",
                    metric.name
                ));
            }
            let delta = if held.value == 0.0 {
                if metric.value == held.value {
                    0.0
                } else if metric.value > held.value {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                }
            } else {
                (metric.value - held.value) / held.value.abs()
            };
            compared += 1;
            if regression(held.value, metric.value, metric.better, tolerance) {
                regressions += 1;
                lines.push(format!(
                    "regression {} {} {} {} > {:.2}% (baseline {:.4}, candidate {:.4})",
                    candidate.kind,
                    run.label,
                    metric.name,
                    percent(delta),
                    tolerance * 100.0,
                    held.value,
                    metric.value
                ));
            } else {
                lines.push(format!(
                    "ok {} {} {} {} (baseline {:.4}, candidate {:.4})",
                    candidate.kind,
                    run.label,
                    metric.name,
                    percent(delta),
                    held.value,
                    metric.value
                ));
            }
        }
        for held in &reference.metrics {
            if run.metric(&held.name).is_none() {
                return Err(format!(
                    "the candidate run {} lacks the baseline metric {}",
                    run.label, held.name
                ));
            }
        }
    }
    lines.push(format!(
        "compared {} metrics with tolerance {:.2}%: {} regressions",
        compared,
        tolerance * 100.0,
        regressions
    ));
    Ok(Comparison {
        lines,
        regressions,
        compared,
    })
}
