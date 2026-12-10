use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_exec::Cancel;
use grana_i18n::Fault;
use grana_report::Quality;
use grana_volume::Fingerprint;

use super::{ANALYSIS_REVISION, RESULT};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    #[serde(with = "super::hash::hex")]
    pub(super) protocol: u64,
    pub(super) build: String,
    pub(super) content: Fingerprint,
    pub(super) bytes: u64,
    pub(super) artifacts: Vec<Artifact>,
    pub(super) labels: Vec<String>,
    pub(super) objects: usize,
    pub(super) detail: String,
    pub(super) quality: Vec<Quality>,
    pub(super) voxel: [f32; 3],
    pub(super) calibration: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Artifact {
    pub(super) name: String,
    pub(super) bytes: u64,
    pub(super) content: Fingerprint,
    pub(super) complete: bool,
}

pub(super) fn completed(
    folder: &Path,
    digest: u64,
    build: &str,
    evidence: &Evidence,
    artifacts: &[String],
    cancel: &Cancel,
) -> Option<Record> {
    let text = std::fs::read_to_string(folder.join(RESULT)).ok()?;
    let record = toml::from_str::<Record>(&text).ok()?;
    (record.protocol == digest
        && record.build == build
        && record.content == evidence.content
        && record.bytes == evidence.bytes
        && artifacts
            .iter()
            .all(|name| record.artifacts.iter().any(|entry| &entry.name == name))
        && record
            .artifacts
            .iter()
            .all(|entry| verified(folder, entry, cancel)))
    .then_some(record)
}

pub(super) fn artifact_of(folder: &Path, name: &str, cancel: &Cancel) -> Result<Artifact, Fault> {
    let path = folder.join(name);
    let sampled = grana_file::sampled(&path, cancel, &|_| false)
        .map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?
        .ok_or(Fault::Cancelled)?;
    Ok(Artifact {
        name: name.to_string(),
        bytes: sampled.bytes,
        content: sampled.content,
        complete: sampled.complete,
    })
}

pub(super) fn verified(folder: &Path, entry: &Artifact, cancel: &Cancel) -> bool {
    match grana_file::sampled(&folder.join(&entry.name), cancel, &|_| false) {
        Ok(Some(sampled)) => {
            sampled.bytes == entry.bytes
                && sampled.content == entry.content
                && sampled.complete == entry.complete
        }
        _ => false,
    }
}

pub(super) fn build() -> String {
    format!("{}/{}", env!("CARGO_PKG_VERSION"), ANALYSIS_REVISION)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Evidence {
    pub(super) content: Fingerprint,
    pub(super) bytes: u64,
    pub(super) modified: Option<u64>,
    pub(super) complete: bool,
}

pub(super) fn empty() -> Evidence {
    Evidence {
        content: Fingerprint::new([0; 32]),
        bytes: 0,
        modified: None,
        complete: false,
    }
}

pub(super) fn sampled(dataset: &Path, cancel: &Cancel) -> Result<Option<Evidence>, Fault> {
    let sampled = grana_file::sampled(dataset, cancel, &derived).map_err(|error| Fault::Read {
        path: dataset.display().to_string(),
        detail: error.to_string(),
    })?;
    let Some(sampled) = sampled else {
        return Ok(None);
    };
    Ok(Some(Evidence {
        content: sampled.content,
        bytes: sampled.bytes,
        modified: modified_of(dataset),
        complete: sampled.complete,
    }))
}

fn derived(name: &str) -> bool {
    name.split('/').any(|part| part == "labels")
}

fn modified_of(dataset: &Path) -> Option<u64> {
    let metadata = std::fs::metadata(dataset).ok()?;
    if metadata.is_dir() {
        let mut latest = modified(&metadata);
        let mut stack = vec![dataset.to_path_buf()];
        while let Some(folder) = stack.pop() {
            for entry in std::fs::read_dir(&folder).ok()? {
                let entry = entry.ok()?;
                let path = entry.path();
                let metadata = entry.metadata().ok()?;
                if metadata.is_dir() {
                    stack.push(path);
                } else {
                    let name = path
                        .strip_prefix(dataset)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    if !derived(&name) {
                        latest = latest.max(modified(&metadata));
                    }
                }
            }
        }
        latest
    } else {
        modified(&metadata)
    }
}

fn modified(metadata: &std::fs::Metadata) -> Option<u64> {
    metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|elapsed| elapsed.as_secs())
}
