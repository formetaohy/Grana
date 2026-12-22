use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

const FORMAT: u32 = 1;

fn default_relative() -> f64 {
    0.02
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub name: String,
    pub value: f64,
    #[serde(default = "default_relative")]
    pub relative: f64,
    #[serde(default)]
    pub absolute: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Golden {
    pub format: u32,
    pub name: String,
    #[serde(default, rename = "metric")]
    pub metrics: Vec<Expected>,
}

impl Golden {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        let golden = toml::from_str::<Self>(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
        golden
            .validate()
            .map_err(|error| format!("invalid golden {}: {error}", path.display()))?;
        Ok(golden)
    }

    pub fn write(
        path: &Path,
        name: &str,
        values: &BTreeMap<String, f64>,
        previous: Option<&Self>,
    ) -> Result<(), String> {
        if values.is_empty() {
            return Err("no quality metric was collected for the golden baseline".to_string());
        }
        let metrics = match previous {
            Some(previous) => {
                let mut metrics = Vec::with_capacity(previous.metrics.len());
                for held in &previous.metrics {
                    let value = values
                        .get(&held.name)
                        .copied()
                        .ok_or_else(|| format!("the collected metrics hold no {}", held.name))?;
                    metrics.push(Expected {
                        name: held.name.clone(),
                        value,
                        relative: held.relative,
                        absolute: held.absolute,
                    });
                }
                metrics
            }
            None => values
                .iter()
                .map(|(name, value)| Expected {
                    name: name.clone(),
                    value: *value,
                    relative: default_relative(),
                    absolute: 0.0,
                })
                .collect(),
        };
        let golden = Self {
            format: FORMAT,
            name: name.to_string(),
            metrics,
        };
        golden.validate()?;
        let text = toml::to_string_pretty(&golden).map_err(|error| error.to_string())?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, text)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!(
                "format {} is not supported; expected {FORMAT}",
                self.format
            ));
        }
        if self.name.trim().is_empty() {
            return Err("the golden baseline has no name".to_string());
        }
        if self.metrics.is_empty() {
            return Err("the golden baseline lists no metric".to_string());
        }
        let mut names = BTreeSet::new();
        for metric in &self.metrics {
            if metric.name.trim().is_empty() || metric.name != metric.name.trim() {
                return Err("a golden metric name is empty or padded".to_string());
            }
            if !names.insert(metric.name.clone()) {
                return Err(format!("the golden metric {} is listed twice", metric.name));
            }
            if !metric.value.is_finite()
                || !metric.relative.is_finite()
                || metric.relative < 0.0
                || !metric.absolute.is_finite()
                || metric.absolute < 0.0
            {
                return Err(format!(
                    "the golden metric {} holds a non-finite or negative bound",
                    metric.name
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    lines: Vec<String>,
    checks: usize,
    failures: usize,
    max_error: f64,
    flags: Vec<(String, f64)>,
}

impl Outcome {
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn checks(&self) -> usize {
        self.checks
    }

    pub fn failures(&self) -> usize {
        self.failures
    }

    pub fn max_error(&self) -> f64 {
        self.max_error
    }

    pub fn flags(&self) -> &[(String, f64)] {
        &self.flags
    }

    pub fn ok(&self) -> bool {
        self.failures == 0
    }
}

fn flag_name(metric: &str) -> String {
    let mut name = String::from("golden_");
    for character in metric.chars() {
        if character.is_ascii_alphanumeric() {
            name.push(character.to_ascii_lowercase());
        } else {
            name.push('_');
        }
    }
    name.push_str("_ok");
    name
}

fn csv_table(path: &Path) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let rows = grana_measure::csv::parse(&text)
        .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
    let mut rows = rows.into_iter();
    let header = rows.next().unwrap_or_default();
    Ok((header, rows.collect()))
}

fn find_file(
    root: &Path,
    test: &dyn Fn(&Path) -> bool,
) -> Result<Option<std::path::PathBuf>, String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = std::fs::read_dir(&folder)
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
            {
                pending.push(path);
            } else if test(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found.into_iter().next())
}

fn insert_value(values: &mut BTreeMap<String, f64>, key: String, value: f64) -> Result<(), String> {
    if let Some(held) = values.insert(key.clone(), value)
        && held != value
    {
        return Err(format!(
            "the output holds two different values for the metric {key}"
        ));
    }
    Ok(())
}

fn parse_number(key: &str, text: &str) -> Result<Option<f64>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let value = trimmed
        .parse::<f64>()
        .map_err(|_| format!("the metric {key} holds `{trimmed}`, not a number"))?;
    if !value.is_finite() {
        return Err(format!("the metric {key} is not finite"));
    }
    Ok(Some(value))
}

pub fn collect(directory: &Path) -> Result<BTreeMap<String, f64>, String> {
    let mut values = BTreeMap::new();
    let quality_path = directory.join("quality.csv");
    if quality_path.is_file() {
        let (header, rows) = csv_table(&quality_path)?;
        let column = |name: &str| {
            header
                .iter()
                .position(|held| held == name)
                .ok_or_else(|| format!("{} holds no {name} column", quality_path.display()))
        };
        let metric = column("metric")?;
        let mean = column("mean")?;
        let deviation = column("deviation")?;
        for row in rows {
            let Some(name) = row.get(metric).filter(|name| !name.trim().is_empty()) else {
                continue;
            };
            let name = name.trim();
            if let Some(value) = row
                .get(mean)
                .map(|text| parse_number(&format!("{name}.mean"), text))
                .transpose()?
                .flatten()
            {
                insert_value(&mut values, format!("{name}.mean"), value)?;
            }
            if let Some(value) = row
                .get(deviation)
                .map(|text| parse_number(&format!("{name}.deviation"), text))
                .transpose()?
                .flatten()
            {
                insert_value(&mut values, format!("{name}.deviation"), value)?;
            }
        }
    }
    if let Some(objects_path) = find_file(directory, &|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with("-objects.csv"))
    })? {
        let (header, rows) = csv_table(&objects_path)?;
        if let Some(track) = header.iter().position(|name| name == "track") {
            let tracks = rows
                .iter()
                .filter_map(|row| row.get(track))
                .filter(|value| !value.trim().is_empty())
                .collect::<BTreeSet<_>>();
            insert_value(
                &mut values,
                "objects.track.distinct".to_string(),
                tracks.len() as f64,
            )?;
        }
        if let Some(frame) = header.iter().position(|name| name == "frame") {
            let frames = rows
                .iter()
                .filter_map(|row| row.get(frame))
                .filter(|value| !value.trim().is_empty())
                .collect::<BTreeSet<_>>();
            insert_value(
                &mut values,
                "objects.frame.distinct".to_string(),
                frames.len() as f64,
            )?;
        }
    }
    let mut coloc_files = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let entries = std::fs::read_dir(&folder)
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_dir()
            {
                pending.push(path);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("coloc-") && name.ends_with(".csv"))
            {
                coloc_files.push(path);
            }
        }
    }
    coloc_files.sort();
    let multiple = coloc_files.len() > 1;
    for path in coloc_files {
        let (header, rows) = csv_table(&path)?;
        let scope = header.iter().position(|name| name == "scope");
        let Some(scope) = scope else {
            continue;
        };
        let Some(series) = rows
            .iter()
            .find(|row| row.get(scope).is_some_and(|value| value == "series"))
        else {
            continue;
        };
        let prefix = if multiple {
            format!(
                "coloc.{}.",
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .unwrap_or("pair")
                    .trim_start_matches("coloc-")
            )
        } else {
            "coloc.".to_string()
        };
        for (index, name) in header.iter().enumerate() {
            if index == scope || name == "frame" || name == "voxels" {
                continue;
            }
            let key = format!("{prefix}{name}");
            if let Some(value) = series
                .get(index)
                .map(|text| parse_number(&key, text))
                .transpose()?
                .flatten()
            {
                insert_value(&mut values, key, value)?;
            }
        }
    }
    if values.is_empty() {
        return Err(format!(
            "{} holds no analysis quality table to compare",
            directory.display()
        ));
    }
    Ok(values)
}

pub fn evaluate(directory: &Path, golden: &Golden) -> Result<Outcome, String> {
    golden.validate()?;
    let values = collect(directory)?;
    let mut lines = Vec::new();
    let mut failures = 0usize;
    let mut max_error = 0.0f64;
    let mut flags = Vec::new();
    for metric in &golden.metrics {
        let Some(actual) = values.get(&metric.name).copied() else {
            failures += 1;
            lines.push(format!("fail {} missing", metric.name));
            flags.push((flag_name(&metric.name), 0.0));
            continue;
        };
        let difference = (actual - metric.value).abs();
        let tolerance = metric.absolute + metric.relative * metric.value.abs();
        let error = if metric.value == 0.0 {
            difference
        } else {
            difference / metric.value.abs()
        };
        if error.is_finite() {
            max_error = max_error.max(error);
        }
        if difference > tolerance {
            failures += 1;
            lines.push(format!(
                "fail {} {} expected {} tolerance {}",
                metric.name, actual, metric.value, tolerance
            ));
            flags.push((flag_name(&metric.name), 0.0));
        } else {
            flags.push((flag_name(&metric.name), 1.0));
        }
    }
    lines.push(format!(
        "golden {} checks={} failures={} max_error={:.4}",
        golden.name,
        golden.metrics.len(),
        failures,
        max_error
    ));
    Ok(Outcome {
        lines,
        checks: golden.metrics.len(),
        failures,
        max_error,
        flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_file_parses_and_evaluates_quality_csv() {
        let root =
            std::env::temp_dir().join(format!("grana-quality-golden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let output = root.join("out");
        let dataset = output.join("sample");
        std::fs::create_dir_all(&dataset).unwrap();
        std::fs::write(
            output.join("quality.csv"),
            "group,dataset,scene,status,set_key,set,kind,objects,metric,unit,mean,deviation\n,,,ok,spots,Spots,Spots,1315,objects,,1315,\n,,,ok,spots,Spots,Spots,1315,diameter_um,um,3.228,0.710\n",
        )
        .unwrap();
        std::fs::write(
            dataset.join("sample-objects.csv"),
            "frame,object,track\n1,1,1\n1,2,2\n2,1,1\n",
        )
        .unwrap();
        let golden_path = root.join("golden.toml");
        std::fs::write(
            &golden_path,
            "format = 1\nname = \"spots\"\n\n[[metric]]\nname = \"objects.mean\"\nvalue = 1315.0\nrelative = 0.0\n\n[[metric]]\nname = \"diameter_um.mean\"\nvalue = 3.2\nrelative = 0.02\n\n[[metric]]\nname = \"objects.track.distinct\"\nvalue = 2\nrelative = 0.0\n",
        )
        .unwrap();
        let golden = Golden::read(&golden_path).unwrap();
        let outcome = evaluate(&output, &golden).unwrap();
        assert!(outcome.ok(), "{:?}", outcome.lines());
        assert_eq!(outcome.checks(), 3);
        assert!(
            (outcome.max_error() - 0.028 / 3.2).abs() < 1.0e-12,
            "{}",
            outcome.max_error()
        );
        assert!(outcome.flags().iter().all(|(_, flag)| *flag == 1.0));
        let values = collect(&output).unwrap();
        Golden::write(&golden_path, "spots", &values, Some(&golden)).unwrap();
        let updated = Golden::read(&golden_path).unwrap();
        assert_eq!(updated.metrics.len(), golden.metrics.len());
        assert_eq!(updated.metrics[1].relative, golden.metrics[1].relative);
        assert!((updated.metrics[1].value - 3.228).abs() < 1.0e-9);
        std::fs::write(
            &golden_path,
            "format = 1\nname = \"wrong\"\n\n[[metric]]\nname = \"objects.mean\"\nvalue = 1300\nrelative = 0.0\n",
        )
        .unwrap();
        let golden = Golden::read(&golden_path).unwrap();
        let outcome = evaluate(&output, &golden).unwrap();
        assert!(!outcome.ok());
        assert_eq!(outcome.failures(), 1);
        std::fs::write(
            &golden_path,
            "format = 1\nname = \"twice\"\n\n[[metric]]\nname = \"a\"\nvalue = 1\n\n[[metric]]\nname = \"a\"\nvalue = 2\n",
        )
        .unwrap();
        assert!(Golden::read(&golden_path).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
