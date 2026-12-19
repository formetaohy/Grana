use std::fs;
use std::path::{Path, PathBuf};

use grana_plugin_api::{Digest, Manifest};

use crate::registry::{DEV_LINK, Location, PluginError, remove_path};

const HISTORY: &str = ".history";

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub(crate) version: u32,
    pub(crate) digest: Digest,
    pub(crate) path: PathBuf,
}

fn entry(root: &Path, name: &str, version: u32, digest: Digest) -> PathBuf {
    root.join(HISTORY)
        .join(name)
        .join(format!("{version}-{}", digest.hex()))
}

pub(crate) fn record(
    root: &Path,
    manifest: &Manifest,
    digest: Digest,
    location: &Location,
    backups: &[(PathBuf, PathBuf)],
) -> Result<Vec<PathBuf>, PluginError> {
    let target = entry(root, &manifest.name, manifest.version, digest);
    let mut sources = Vec::new();
    match location {
        Location::Directory(directory) => {
            for (original, backup) in backups {
                if original == directory {
                    sources.push((original.clone(), backup.clone()));
                }
            }
        }
        Location::Files {
            manifest: manifest_path,
            module,
        } => {
            for (original, backup) in backups {
                if original == manifest_path || original == module {
                    sources.push((original.clone(), backup.clone()));
                }
            }
        }
    }
    if sources.is_empty() || target.exists() {
        return Ok(Vec::new());
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|error| PluginError::Io {
            action: "create",
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    if let [(original, backup)] = sources.as_slice()
        && original.is_dir()
    {
        let marker = backup.join(DEV_LINK);
        if marker.exists() {
            fs::remove_file(&marker).map_err(|error| PluginError::Io {
                action: "remove",
                path: marker.display().to_string(),
                detail: error.to_string(),
            })?;
        }
        fs::rename(backup, &target).map_err(|error| PluginError::Io {
            action: "move",
            path: backup.display().to_string(),
            detail: error.to_string(),
        })?;
        return Ok(vec![backup.clone()]);
    }
    fs::create_dir_all(&target).map_err(|error| PluginError::Io {
        action: "create",
        path: target.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut moved = Vec::new();
    for (original, backup) in sources {
        let name = original
            .file_name()
            .ok_or_else(|| PluginError::Io {
                action: "archive",
                path: original.display().to_string(),
                detail: "the path has no file name".to_string(),
            })?
            .to_os_string();
        let destination = target.join(name);
        fs::rename(&backup, &destination).map_err(|error| PluginError::Io {
            action: "move",
            path: backup.display().to_string(),
            detail: error.to_string(),
        })?;
        moved.push(backup);
    }
    Ok(moved)
}

pub(crate) fn list(root: &Path, name: &str) -> Result<Vec<Snapshot>, PluginError> {
    let directory = root.join(HISTORY).join(name);
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(PluginError::Io {
                action: "read",
                path: directory.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    let mut snapshots = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| PluginError::Io {
            action: "read",
            path: directory.display().to_string(),
            detail: error.to_string(),
        })?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(label) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let Some((version, digest)) = label.split_once('-') else {
            continue;
        };
        let Ok(version) = version.parse::<u32>() else {
            continue;
        };
        let Some(digest) = Digest::parse(digest) else {
            continue;
        };
        snapshots.push(Snapshot {
            version,
            digest,
            path,
        });
    }
    snapshots.sort_by_key(|snapshot| (snapshot.version, snapshot.digest));
    Ok(snapshots)
}

pub(crate) fn select<'a>(
    snapshots: &'a [Snapshot],
    name: &str,
    active: u32,
    version: Option<u32>,
) -> Result<&'a Snapshot, PluginError> {
    if let Some(version) = version {
        return snapshots
            .iter()
            .rev()
            .find(|snapshot| snapshot.version == version)
            .ok_or_else(|| PluginError::NoVersion {
                name: name.to_string(),
                version,
            });
    }
    snapshots
        .iter()
        .rev()
        .find(|snapshot| snapshot.version < active)
        .or_else(|| {
            snapshots
                .iter()
                .rev()
                .find(|snapshot| snapshot.version != active)
        })
        .ok_or_else(|| PluginError::NoHistory {
            name: name.to_string(),
        })
}

pub(crate) fn clear(root: &Path, name: &str) -> Result<(), PluginError> {
    remove_path(&root.join(HISTORY).join(name))
}
