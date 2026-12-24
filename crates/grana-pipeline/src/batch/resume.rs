use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_base::exec::Cancel;
use grana_base::fault::Fault;
use grana_core::Fingerprint;
use grana_protocol::ProtocolDigest;
use grana_report::Quality;

use super::discover::WellKey;
use super::{ANALYSIS_REVISION, RESULT};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatasetResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) well: Option<WellKey>,
    pub(super) protocol: ProtocolDigest,
    pub(super) build: String,
    pub(super) content: Fingerprint,
    pub(super) bytes: u64,
    pub(super) artifacts: Vec<Artifact>,
    pub(super) labels: Vec<LabelArtifact>,
    pub(super) objects: usize,
    pub(super) detail: String,
    pub(super) quality: Vec<Quality>,
    pub(super) voxel: [f32; 3],
    pub(super) calibration: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub(super) name: String,
    pub(super) bytes: u64,
    pub(super) content: Fingerprint,
}

impl Artifact {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn content(&self) -> Fingerprint {
        self.content
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelArtifact {
    pub(super) path: String,
    pub(super) bytes: u64,
    pub(super) content: Fingerprint,
}

impl LabelArtifact {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn content(&self) -> Fingerprint {
        self.content
    }
}

impl DatasetResult {
    pub(super) fn relocate_labels(&mut self, work: &Path, folder: &Path) {
        for label in &mut self.labels {
            if let Ok(relative) = Path::new(&label.path).strip_prefix(work) {
                label.path = folder.join(relative).display().to_string();
            }
        }
    }

    pub fn read(folder: &Path) -> Result<Option<Self>, String> {
        let path = folder.join(RESULT);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
        };
        toml::from_str::<Self>(&text)
            .map(Some)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    pub fn well(&self) -> Option<&WellKey> {
        self.well.as_ref()
    }

    pub fn protocol(&self) -> ProtocolDigest {
        self.protocol
    }

    pub fn build(&self) -> &str {
        &self.build
    }

    pub fn content(&self) -> Fingerprint {
        self.content
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn artifacts(&self) -> &[Artifact] {
        &self.artifacts
    }

    pub fn labels(&self) -> &[LabelArtifact] {
        &self.labels
    }

    pub fn objects(&self) -> usize {
        self.objects
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn quality(&self) -> &[Quality] {
        &self.quality
    }

    pub fn voxel(&self) -> [f32; 3] {
        self.voxel
    }

    pub fn calibration(&self) -> &str {
        &self.calibration
    }
}

pub(super) fn read(folder: &Path) -> Option<DatasetResult> {
    let text = std::fs::read_to_string(folder.join(RESULT)).ok()?;
    toml::from_str::<DatasetResult>(&text).ok()
}

pub(super) fn completed(
    folder: &Path,
    digest: ProtocolDigest,
    build: &str,
    evidence: &Evidence,
    cancel: &Cancel,
) -> Option<DatasetResult> {
    let record = read(folder)?;
    (record.protocol == digest
        && record.build == build
        && record.content == evidence.content
        && record.bytes == evidence.bytes
        && record
            .artifacts
            .iter()
            .all(|entry| verified(folder, entry, cancel))
        && record
            .labels
            .iter()
            .all(|entry| label_verified(entry, cancel)))
    .then_some(record)
}

pub(super) fn artifact_of(folder: &Path, name: &str, cancel: &Cancel) -> Result<Artifact, Fault> {
    let path = folder.join(name);
    let held = digested_at(&path, cancel)?;
    Ok(Artifact {
        name: name.to_string(),
        bytes: held.bytes,
        content: held.content,
    })
}

pub(super) fn label_of(path: &Path, cancel: &Cancel) -> Result<LabelArtifact, Fault> {
    let held = digested_at(path, cancel)?;
    Ok(LabelArtifact {
        path: path.display().to_string(),
        bytes: held.bytes,
        content: held.content,
    })
}

fn digested_at(path: &Path, cancel: &Cancel) -> Result<grana_file::Digested, Fault> {
    grana_file::digested(path, cancel, &|_| false)
        .map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?
        .ok_or(Fault::Cancelled)
}

pub(super) fn verified(folder: &Path, entry: &Artifact, cancel: &Cancel) -> bool {
    matches!(digested_at(&folder.join(&entry.name), cancel), Ok(held) if held.bytes == entry.bytes && held.content == entry.content)
}

pub(super) fn label_verified(entry: &LabelArtifact, cancel: &Cancel) -> bool {
    matches!(digested_at(Path::new(&entry.path), cancel), Ok(held) if held.bytes == entry.bytes && held.content == entry.content)
}

pub(super) fn build() -> String {
    format!("{}/{}", env!("CARGO_PKG_VERSION"), ANALYSIS_REVISION)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Evidence {
    pub(super) content: Fingerprint,
    pub(super) bytes: u64,
    pub(super) modified: Option<u64>,
}

pub(super) fn empty() -> Evidence {
    Evidence {
        content: Fingerprint::new([0; 32]),
        bytes: 0,
        modified: None,
    }
}

pub(super) fn written_labels(folder: &Path, dataset: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(folder.join(RESULT)).ok();
    let record = text
        .as_deref()
        .and_then(|text| toml::from_str::<DatasetResult>(text).ok());
    let Some(record) = record else {
        return Vec::new();
    };
    let mut written = Vec::new();
    for label in &record.labels {
        let Some(name) = relative(Path::new(&label.path), dataset) else {
            continue;
        };
        if let Some(parent) = name.rsplit_once('/').map(|(parent, _)| parent) {
            written.push(format!("{parent}/zarr.json"));
        }
        written.push(name);
    }
    written
}

fn relative(path: &Path, root: &Path) -> Option<String> {
    if let Ok(stripped) = path.strip_prefix(root) {
        return solid(stripped);
    }
    let path = std::fs::canonicalize(path).ok()?;
    let root = std::fs::canonicalize(root).ok()?;
    solid(path.strip_prefix(&root).ok()?)
}

fn solid(path: &Path) -> Option<String> {
    let name = path.to_string_lossy().replace('\\', "/");
    let name = name.trim_end_matches('/').to_string();
    (!name.is_empty()).then_some(name)
}

pub(super) fn digested(
    dataset: &Path,
    scope: &[std::path::PathBuf],
    excluded: &[String],
    cancel: &Cancel,
) -> Result<Option<Evidence>, Fault> {
    if let Some(location) = dataset.to_str()
        && grana_image::is_remote(location)
    {
        if cancel.cancelled() {
            return Ok(None);
        }
        let (content, bytes) = grana_image::remote_digest(location)
            .map_err(|error| Fault::Read {
                path: location.to_string(),
                detail: error.to_string(),
            })?
            .ok_or_else(|| Fault::Read {
                path: location.to_string(),
                detail: "the remote dataset has no listed content".to_string(),
            })?;
        return Ok(Some(Evidence {
            content,
            bytes,
            modified: None,
        }));
    }
    let skip = |name: &str| {
        excluded.iter().any(|prefix| {
            name == prefix
                || name
                    .strip_prefix(prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    };
    if !scope.is_empty() {
        let held =
            grana_file::digested_scope(dataset, scope, cancel).map_err(|error| Fault::Read {
                path: dataset.display().to_string(),
                detail: error.to_string(),
            })?;
        let Some(held) = held else {
            return Ok(None);
        };
        return Ok(Some(Evidence {
            content: held.content,
            bytes: held.bytes,
            modified: scope
                .iter()
                .filter_map(|path| std::fs::metadata(path).ok())
                .filter_map(|metadata| modified(&metadata))
                .max(),
        }));
    }
    let held = grana_file::digested(dataset, cancel, &skip).map_err(|error| Fault::Read {
        path: dataset.display().to_string(),
        detail: error.to_string(),
    })?;
    let Some(held) = held else {
        return Ok(None);
    };
    Ok(Some(Evidence {
        content: held.content,
        bytes: held.bytes,
        modified: modified_of(dataset, excluded),
    }))
}

fn excluded(name: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        name == prefix
            || name
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn modified_of(dataset: &Path, prefixes: &[String]) -> Option<u64> {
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
                    if !excluded(&name, prefixes) {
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
    let nanos = grana_file::modified(metadata);
    (nanos > 0).then_some((nanos / 1_000_000_000) as u64)
}
