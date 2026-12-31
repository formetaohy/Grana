use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::core::model::{CheckReport, Severity};
use crate::validate::{Depth, Findings};

pub const FORMAT_ID: &str = "nnunet";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Split {
    Train,
    Test,
}

impl Split {
    pub fn name(self) -> &'static str {
        match self {
            Self::Train => "train",
            Self::Test => "test",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Case {
    name: String,
    split: Split,
    images: Vec<PathBuf>,
    label: Option<PathBuf>,
}

impl Case {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn split(&self) -> Split {
        self.split
    }

    pub fn images(&self) -> &[PathBuf] {
        &self.images
    }

    pub fn label(&self) -> Option<&Path> {
        self.label.as_deref()
    }
}

#[derive(Clone, Debug)]
pub struct Dataset {
    name: String,
    tensor_size: String,
    channels: Vec<(u32, String)>,
    labels: Vec<(String, u32)>,
    training: usize,
    test: usize,
    file_ending: String,
    cases: Vec<Case>,
}

impl Dataset {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn tensor_size(&self) -> &str {
        &self.tensor_size
    }

    pub fn channels(&self) -> &[(u32, String)] {
        &self.channels
    }

    pub fn labels(&self) -> &[(String, u32)] {
        &self.labels
    }

    pub fn training(&self) -> usize {
        self.training
    }

    pub fn test(&self) -> usize {
        self.test
    }

    pub fn file_ending(&self) -> &str {
        &self.file_ending
    }

    pub fn cases(&self) -> &[Case] {
        &self.cases
    }
}

pub fn is_dataset(path: &Path) -> bool {
    if !path.is_dir() || !path.join("dataset.json").is_file() {
        return false;
    }
    ["imagesTr", "labelsTr", "imagesTs"]
        .iter()
        .any(|name| path.join(name).is_dir())
}

fn entries(directory: &Path, ending: &str) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut files = BTreeMap::new();
    let reader = match std::fs::read_dir(directory) {
        Ok(reader) => reader,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(error) => return Err(format!("failed to read {}: {error}", directory.display())),
    };
    for entry in reader {
        let entry =
            entry.map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(ending) else {
            continue;
        };
        files.insert(stem.to_string(), entry.path());
    }
    Ok(files)
}

fn channel_of(stem: &str) -> Option<(&str, u32)> {
    let (case, suffix) = stem.rsplit_once('_')?;
    if suffix.len() != 4 || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((case, suffix.parse().ok()?))
}

fn names_field(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Vec<(u32, String)>, String> {
    let value = object
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("dataset.json holds no `{key}` object"))?;
    let mut named = Vec::with_capacity(value.len());
    for (index, name) in value {
        let index = index
            .parse::<u32>()
            .map_err(|_| format!("the `{key}` index `{index}` is not a number"))?;
        let name = name
            .as_str()
            .ok_or_else(|| format!("the `{key}` name of index {index} is not a string"))?;
        named.push((index, name.to_string()));
    }
    named.sort_by_key(|(index, _)| *index);
    Ok(named)
}

pub fn read(path: &Path) -> Result<Dataset, String> {
    let source = path.join("dataset.json");
    let text = std::fs::read_to_string(&source)
        .map_err(|error| format!("failed to read {}: {error}", source.display()))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not valid json: {error}", source.display()))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("{} is not a json object", source.display()))?;
    let channels =
        names_field(object, "channel_names").or_else(|_| names_field(object, "modality"))?;
    let labels = object
        .get("labels")
        .and_then(Value::as_object)
        .ok_or_else(|| "dataset.json holds no `labels` object".to_string())?;
    let mut named = Vec::with_capacity(labels.len());
    for (name, id) in labels {
        let id = id
            .as_u64()
            .and_then(|id| u32::try_from(id).ok())
            .ok_or_else(|| format!("the label `{name}` has no integer id"))?;
        named.push((name.clone(), id));
    }
    named.sort_by(|left, right| left.1.cmp(&right.1).then(left.0.cmp(&right.0)));
    let training = object
        .get("numTraining")
        .and_then(Value::as_u64)
        .ok_or_else(|| "dataset.json holds no `numTraining` count".to_string())?
        as usize;
    let test = object
        .get("numTest")
        .and_then(Value::as_u64)
        .unwrap_or_default() as usize;
    let file_ending = object
        .get("file_ending")
        .and_then(Value::as_str)
        .ok_or_else(|| "dataset.json holds no `file_ending` string".to_string())?
        .to_string();
    if !file_ending.starts_with('.') {
        return Err(format!(
            "the file ending `{file_ending}` does not start with a dot"
        ));
    }
    let tensor_size = object
        .get("tensorImageSize")
        .and_then(Value::as_str)
        .unwrap_or("3D")
        .to_string();
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            path.file_name()
                .and_then(|value| value.to_str())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut cases = Vec::new();
    let training_images = entries(&path.join("imagesTr"), &file_ending)?;
    let training_labels = entries(&path.join("labelsTr"), &file_ending)?;
    let mut grouped: BTreeMap<String, BTreeMap<u32, PathBuf>> = BTreeMap::new();
    for (stem, file) in &training_images {
        let Some((case, channel)) = channel_of(stem) else {
            return Err(format!(
                "the training image `{}` has no _NNNN channel suffix",
                file.display()
            ));
        };
        grouped
            .entry(case.to_string())
            .or_default()
            .insert(channel, file.clone());
    }
    for (case, images) in &grouped {
        let label = training_labels.get(case).cloned();
        cases.push(Case {
            name: case.clone(),
            split: Split::Train,
            images: images.values().cloned().collect(),
            label,
        });
    }
    let test_images = entries(&path.join("imagesTs"), &file_ending)?;
    let test_labels = entries(&path.join("labelsTs"), &file_ending)?;
    let mut grouped: BTreeMap<String, BTreeMap<u32, PathBuf>> = BTreeMap::new();
    for (stem, file) in &test_images {
        let Some((case, channel)) = channel_of(stem) else {
            return Err(format!(
                "the test image `{}` has no _NNNN channel suffix",
                file.display()
            ));
        };
        grouped
            .entry(case.to_string())
            .or_default()
            .insert(channel, file.clone());
    }
    for (case, images) in &grouped {
        let label = test_labels.get(case).cloned();
        cases.push(Case {
            name: case.clone(),
            split: Split::Test,
            images: images.values().cloned().collect(),
            label,
        });
    }
    Ok(Dataset {
        name,
        tensor_size,
        channels,
        labels: named,
        training,
        test,
        file_ending,
        cases,
    })
}

fn copy_findings(findings: &mut Findings, file: &Path, report: &crate::validate::Report) {
    for finding in report.findings() {
        if finding.severity != Severity::Error {
            continue;
        }
        let message = format!("{}: {}", file.display(), finding.message);
        findings.error(&finding.code, message, finding.offset);
    }
}

pub fn check(path: &Path, depth: Depth) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed("nnU-Net dataset.json fields, channel names, labels and file ending");
    let dataset = match read(path) {
        Ok(dataset) => dataset,
        Err(detail) => {
            findings.error("dataset_json", detail, None);
            return findings.finish();
        }
    };
    findings.performed("training and test image and label naming with channel suffixes");
    let channels = dataset.channels.len().max(1) as u32;
    let train = dataset
        .cases
        .iter()
        .filter(|case| case.split == Split::Train)
        .count();
    let test = dataset
        .cases
        .iter()
        .filter(|case| case.split == Split::Test)
        .count();
    if train != dataset.training {
        findings.error(
            "training_count",
            format!(
                "dataset.json names {} training cases but imagesTr holds {train}",
                dataset.training
            ),
            None,
        );
    }
    if test != dataset.test {
        findings.error(
            "test_count",
            format!(
                "dataset.json names {} test cases but imagesTs holds {test}",
                dataset.test
            ),
            None,
        );
    }
    for case in &dataset.cases {
        if case.images.len() != channels as usize {
            findings.error(
                "channel_count",
                format!(
                    "the {} case `{}` holds {} image channels where dataset.json names {channels}",
                    case.split.name(),
                    case.name,
                    case.images.len()
                ),
                None,
            );
        }
        if case.split == Split::Train && case.label.is_none() {
            findings.error(
                "missing_label",
                format!("the training case `{}` has no label in labelsTr", case.name),
                None,
            );
        }
    }
    findings.performed(match depth {
        Depth::Full => "per-file headers, payloads, gzip members and checksums",
        Depth::HeadersOnly => "per-file headers and geometry",
    });
    findings.performed("image and label voxel extents match");
    for case in &dataset.cases {
        let mut extents: Vec<(PathBuf, Option<[u32; 3]>)> = Vec::new();
        for file in case.images.iter().chain(case.label.iter()) {
            let report = match crate::validate::check_depth(file, depth, false) {
                Ok(Some(report)) => report,
                Ok(None) => {
                    findings.error(
                        "format",
                        format!("{} is not a microscopy format grana reads", file.display()),
                        None,
                    );
                    extents.push((file.clone(), None));
                    continue;
                }
                Err(error) => {
                    findings.error("open_failed", error.to_string(), None);
                    extents.push((file.clone(), None));
                    continue;
                }
            };
            copy_findings(&mut findings, file, &report);
            extents.push((
                file.clone(),
                report.summary().map(|summary| summary.extent()),
            ));
        }
        let reference = case
            .images
            .first()
            .and_then(|file| extents.iter().find(|(path, _)| path == file))
            .and_then(|(_, extent)| *extent);
        if let Some(reference) = reference {
            for (file, extent) in &extents {
                if let Some(extent) = extent
                    && *extent != reference
                {
                    findings.error(
                        "extent_mismatch",
                        format!(
                            "{} holds {}x{}x{} voxels where {} holds {}x{}x{}",
                            file.display(),
                            extent[0],
                            extent[1],
                            extent[2],
                            case.images[0].display(),
                            reference[0],
                            reference[1],
                            reference[2]
                        ),
                        None,
                    );
                }
            }
        }
    }
    findings.performed("sample image and label file counts");
    findings.finish()
}
