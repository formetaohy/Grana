use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::registry::PluginError;

const LOCK_FILE: &str = "locks.toml";

const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    name: String,
    version: u32,
}

impl Lock {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> u32 {
        self.version
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LockFile {
    format: u32,
    #[serde(default, rename = "lock")]
    locks: Vec<Lock>,
}

fn read(root: &Path) -> Result<LockFile, PluginError> {
    let path = root.join(LOCK_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LockFile {
                format: FORMAT,
                locks: Vec::new(),
            });
        }
        Err(error) => return Err(PluginError::io("read", &path, error)),
    };
    let file = toml::from_str::<LockFile>(&text).map_err(|error| PluginError::Locks {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if file.format != FORMAT {
        return Err(PluginError::Locks {
            path: path.display().to_string(),
            detail: format!("format {} is not supported", file.format),
        });
    }
    Ok(file)
}

fn write(root: &Path, file: &LockFile) -> Result<(), PluginError> {
    fs::create_dir_all(root).map_err(|error| PluginError::io("create", root, error))?;
    let path = root.join(LOCK_FILE);
    let text = toml::to_string_pretty(file).map_err(|error| PluginError::Locks {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))
}

pub(crate) fn list(root: &Path) -> Result<Vec<Lock>, PluginError> {
    Ok(read(root)?.locks)
}

pub(crate) fn get(root: &Path, name: &str) -> Result<Option<Lock>, PluginError> {
    Ok(read(root)?.locks.into_iter().find(|held| held.name == name))
}

pub(crate) fn set(root: &Path, name: &str, version: u32) -> Result<Lock, PluginError> {
    if version == 0 {
        return Err(PluginError::Version {
            name: name.to_string(),
            detail: "a plugin version is a positive whole number".to_string(),
        });
    }
    let mut file = read(root)?;
    let lock = Lock {
        name: name.to_string(),
        version,
    };
    match file.locks.iter_mut().find(|held| held.name == name) {
        Some(held) => *held = lock.clone(),
        None => file.locks.push(lock.clone()),
    }
    write(root, &file)?;
    Ok(lock)
}

pub(crate) fn remove(root: &Path, name: &str) -> Result<(), PluginError> {
    let mut file = read(root)?;
    let before = file.locks.len();
    file.locks.retain(|held| held.name != name);
    if file.locks.len() == before {
        return Err(PluginError::NotLocked {
            name: name.to_string(),
        });
    }
    write(root, &file)
}
