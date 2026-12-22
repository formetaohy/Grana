pub mod checkpoint;
pub mod metric;
pub mod plan;

use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MANIFEST: &str = ".grana-artifact.toml";

pub const SIDECAR_SUFFIX: &str = ".artifact.toml";

const FORMAT: u32 = 1;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the artifact target {path} does not exist")]
    MissingTarget { path: String },
    #[error("the artifact at {target} has no manifest at {manifest}")]
    MissingManifest { target: String, manifest: String },
    #[error("failed to read {path}: {detail}")]
    Read { path: String, detail: String },
    #[error("failed to write {path}: {detail}")]
    Write { path: String, detail: String },
    #[error("the artifact manifest at {path} is not valid toml: {detail}")]
    Toml { path: String, detail: String },
    #[error("the artifact manifest at {path} uses unsupported format {format}")]
    Format { path: String, format: u32 },
    #[error("the artifact manifest at {path} lists no files")]
    Empty { path: String },
    #[error("the artifact manifest at {path} lists the unsafe path {entry}")]
    Unsafe { path: String, entry: String },
    #[error("the artifact manifest at {path} holds an invalid digest for {entry}")]
    Digest { path: String, entry: String },
    #[error("failed to walk {path}: {detail}")]
    Walk { path: String, detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    path: String,
    bytes: u64,
    sha256: String,
}

impl Entry {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    format: u32,
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metrics: Option<crate::metric::Metrics>,
    #[serde(default, rename = "file")]
    files: Vec<Entry>,
}

impl Manifest {
    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }

    pub fn metrics(&self) -> Option<&crate::metric::Metrics> {
        self.metrics.as_ref()
    }

    pub fn files(&self) -> &[Entry] {
        &self.files
    }

    pub fn read(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|error| Error::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let manifest = toml::from_str::<Self>(&text).map_err(|error| Error::Toml {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        manifest.checked(path)?;
        Ok(manifest)
    }

    fn checked(&self, path: &Path) -> Result<(), Error> {
        if self.format != FORMAT {
            return Err(Error::Format {
                path: path.display().to_string(),
                format: self.format,
            });
        }
        if self.files.is_empty() {
            return Err(Error::Empty {
                path: path.display().to_string(),
            });
        }
        for entry in &self.files {
            if !safe(&entry.path) {
                return Err(Error::Unsafe {
                    path: path.display().to_string(),
                    entry: entry.path.clone(),
                });
            }
            if !digest(&entry.sha256) {
                return Err(Error::Digest {
                    path: path.display().to_string(),
                    entry: entry.path.clone(),
                });
            }
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String, Error> {
        toml::to_string_pretty(self).map_err(|error| Error::Write {
            path: String::new(),
            detail: error.to_string(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    Missing,
    Size { expected: u64, actual: u64 },
    Digest { expected: String, actual: String },
    Unreadable { detail: String },
}

impl fmt::Display for State {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ok => formatter.write_str("ok"),
            Self::Missing => formatter.write_str("missing"),
            Self::Size { expected, actual } => {
                write!(formatter, "size expected {expected} found {actual}")
            }
            Self::Digest { expected, actual } => {
                write!(formatter, "sha256 expected {expected} found {actual}")
            }
            Self::Unreadable { detail } => write!(formatter, "unreadable: {detail}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    path: String,
    state: State,
}

impl Check {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn ok(&self) -> bool {
        matches!(self.state, State::Ok)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    kind: String,
    checks: Vec<Check>,
    bytes: u64,
}

impl Report {
    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn checks(&self) -> &[Check] {
        &self.checks
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn file_count(&self) -> usize {
        self.checks.len()
    }

    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|check| !check.ok())
    }

    pub fn failed_count(&self) -> usize {
        self.failures().count()
    }

    pub fn ok(&self) -> bool {
        self.failed_count() == 0
    }
}

pub struct Located {
    manifest_path: PathBuf,
    root: PathBuf,
    manifest: Manifest,
}

impl Located {
    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn verify(&self) -> Report {
        let mut checks = Vec::with_capacity(self.manifest.files.len());
        let mut bytes = 0u64;
        for entry in &self.manifest.files {
            bytes += entry.bytes;
            checks.push(check_entry(&self.root, entry));
        }
        Report {
            kind: self.manifest.kind.clone(),
            checks,
            bytes,
        }
    }
}

pub fn locate(target: &Path) -> Result<Located, Error> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if target.is_file() && name.ends_with(SIDECAR_SUFFIX) {
        let root = parent(target).to_path_buf();
        let manifest = Manifest::read(target)?;
        return Ok(Located {
            manifest_path: target.to_path_buf(),
            root,
            manifest,
        });
    }
    if !target.exists() {
        return Err(Error::MissingTarget {
            path: target.display().to_string(),
        });
    }
    let (manifest_path, root) = if target.is_dir() {
        (target.join(MANIFEST), target.to_path_buf())
    } else {
        (sidecar(target), parent(target).to_path_buf())
    };
    if !manifest_path.is_file() {
        return Err(Error::MissingManifest {
            target: target.display().to_string(),
            manifest: manifest_path.display().to_string(),
        });
    }
    let manifest = Manifest::read(&manifest_path)?;
    Ok(Located {
        manifest_path,
        root,
        manifest,
    })
}

pub fn record_path(kind: &str, target: &Path) -> Result<PathBuf, Error> {
    record_path_with(kind, target, None)
}

pub fn record_path_with(
    kind: &str,
    target: &Path,
    fingerprint: Option<&str>,
) -> Result<PathBuf, Error> {
    if target.is_dir() {
        record_directory_with(kind, target, fingerprint)
    } else if target.is_file() {
        record_file_with(kind, target, fingerprint)
    } else {
        Err(Error::MissingTarget {
            path: target.display().to_string(),
        })
    }
}

pub fn record_file(kind: &str, file: &Path) -> Result<PathBuf, Error> {
    record_file_with(kind, file, None)
}

fn record_file_with(kind: &str, file: &Path, fingerprint: Option<&str>) -> Result<PathBuf, Error> {
    if !file.is_file() {
        return Err(Error::MissingTarget {
            path: file.display().to_string(),
        });
    }
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| Error::Write {
            path: file.display().to_string(),
            detail: "the file name is not valid utf-8".to_string(),
        })?;
    let entry = entry_of(file, name.to_string())?;
    let manifest = Manifest {
        format: FORMAT,
        kind: kind.to_string(),
        fingerprint: fingerprint.map(str::to_string),
        metrics: Some(crate::metric::Metrics::capture()),
        files: vec![entry],
    };
    let path = sidecar(file);
    write(&path, &manifest)?;
    Ok(path)
}

pub fn record_directory(kind: &str, directory: &Path) -> Result<PathBuf, Error> {
    record_directory_with(kind, directory, None)
}

fn record_directory_with(
    kind: &str,
    directory: &Path,
    fingerprint: Option<&str>,
) -> Result<PathBuf, Error> {
    if !directory.is_dir() {
        return Err(Error::MissingTarget {
            path: directory.display().to_string(),
        });
    }
    let manifest_path = directory.join(MANIFEST);
    let mut files = Vec::new();
    walk(directory, directory, &manifest_path, &mut files)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let manifest = Manifest {
        format: FORMAT,
        kind: kind.to_string(),
        fingerprint: fingerprint.map(str::to_string),
        metrics: Some(crate::metric::Metrics::capture()),
        files,
    };
    manifest.checked(&manifest_path)?;
    write(&manifest_path, &manifest)?;
    Ok(manifest_path)
}

pub fn current(target: &Path, kind: &str, fingerprint: &str) -> bool {
    let Ok(located) = locate(target) else {
        return false;
    };
    let manifest = located.manifest();
    if manifest.kind != kind || manifest.fingerprint.as_deref() != Some(fingerprint) {
        return false;
    }
    located.verify().ok()
}

fn write(path: &Path, manifest: &Manifest) -> Result<(), Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| Error::Write {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    let text = manifest.to_toml()?;
    grana_file::write(path, text.as_bytes()).map_err(|error| Error::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

fn walk(
    root: &Path,
    folder: &Path,
    manifest_path: &Path,
    files: &mut Vec<Entry>,
) -> Result<(), Error> {
    let entries = std::fs::read_dir(folder).map_err(|error| Error::Walk {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::Walk {
            path: folder.display().to_string(),
            detail: error.to_string(),
        })?;
        let path = entry.path();
        if grana_file::artifact(&entry.file_name()) {
            continue;
        }
        let kind = entry.file_type().map_err(|error| Error::Walk {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        if kind.is_dir() {
            walk(root, &path, manifest_path, files)?;
            continue;
        }
        if !kind.is_file() || path == manifest_path {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| Error::Walk {
                path: path.display().to_string(),
                detail: "the file lies outside the artifact folder".to_string(),
            })?
            .to_string_lossy()
            .replace('\\', "/");
        files.push(entry_of(&path, relative)?);
    }
    Ok(())
}

fn entry_of(path: &Path, relative: String) -> Result<Entry, Error> {
    let metadata = std::fs::metadata(path).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let digest = grana_file::sha256(path).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    Ok(Entry {
        path: relative,
        bytes: metadata.len(),
        sha256: hex(&digest),
    })
}

fn check_entry(root: &Path, entry: &Entry) -> Check {
    let path = root.join(&entry.path);
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check {
                path: entry.path.clone(),
                state: State::Missing,
            };
        }
        Err(error) => {
            return Check {
                path: entry.path.clone(),
                state: State::Unreadable {
                    detail: error.to_string(),
                },
            };
        }
    };
    if !metadata.is_file() {
        return Check {
            path: entry.path.clone(),
            state: State::Unreadable {
                detail: "the entry is not a file".to_string(),
            },
        };
    }
    let actual_bytes = metadata.len();
    if actual_bytes != entry.bytes {
        return Check {
            path: entry.path.clone(),
            state: State::Size {
                expected: entry.bytes,
                actual: actual_bytes,
            },
        };
    }
    let actual = match grana_file::sha256(&path) {
        Ok(digest) => hex(&digest),
        Err(error) => {
            return Check {
                path: entry.path.clone(),
                state: State::Unreadable {
                    detail: error.to_string(),
                },
            };
        }
    };
    if actual != entry.sha256 {
        return Check {
            path: entry.path.clone(),
            state: State::Digest {
                expected: entry.sha256.clone(),
                actual,
            },
        };
    }
    Check {
        path: entry.path.clone(),
        state: State::Ok,
    }
}

fn sidecar(file: &Path) -> PathBuf {
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    parent(file).join(format!("{name}{SIDECAR_SUFFIX}"))
}

fn parent(target: &Path) -> &Path {
    target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn safe(entry: &str) -> bool {
    let path = Path::new(entry);
    if entry.is_empty() || entry.contains('\\') {
        return false;
    }
    path.components().all(|component| match component {
        Component::Normal(_) => true,
        Component::CurDir => false,
        Component::ParentDir | Component::RootDir | Component::Prefix(_) => false,
    })
}

fn digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_verifies_files_and_detects_tampering() {
        let base = std::env::temp_dir().join(format!("grana-artifact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("out");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), b"alpha").unwrap();
        std::fs::write(folder.join("b.txt"), b"beta").unwrap();
        let manifest = record_path_with("test", &folder, Some("fingerprint")).unwrap();
        assert_eq!(manifest, folder.join(MANIFEST));
        let located = locate(&folder).unwrap();
        assert_eq!(located.manifest().fingerprint(), Some("fingerprint"));
        assert!(located.verify().ok());
        assert!(current(&folder, "test", "fingerprint"));
        assert!(!current(&folder, "test", "other"));
        std::fs::write(folder.join("a.txt"), b"changed").unwrap();
        let report = located.verify();
        assert!(!report.ok());
        assert_eq!(report.failed_count(), 1);
        std::fs::remove_file(folder.join("b.txt")).unwrap();
        assert_eq!(located.verify().failed_count(), 2);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
