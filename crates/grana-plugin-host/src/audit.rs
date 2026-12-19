use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use grana_plugin_api::Digest;
use serde::{Deserialize, Serialize};

use crate::registry::PluginError;

const AUDIT_FILE: &str = "audit.toml";

const FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    at: u64,
    action: String,
    name: String,
    version: u32,
    digest: Digest,
    source: String,
    signature: String,
}

impl AuditEntry {
    pub fn at(&self) -> u64 {
        self.at
    }

    pub fn action(&self) -> &str {
        &self.action
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn signature(&self) -> &str {
        &self.signature
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditLog {
    format: u32,
    #[serde(default, rename = "entry")]
    entries: Vec<AuditEntry>,
}

fn read(root: &Path) -> Result<AuditLog, PluginError> {
    let path = root.join(AUDIT_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(AuditLog {
                format: FORMAT,
                entries: Vec::new(),
            });
        }
        Err(error) => return Err(PluginError::io("read", &path, error)),
    };
    let log = toml::from_str::<AuditLog>(&text).map_err(|error| PluginError::Audit {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if log.format != FORMAT {
        return Err(PluginError::Audit {
            path: path.display().to_string(),
            detail: format!("format {} is not supported", log.format),
        });
    }
    Ok(log)
}

pub(crate) fn append(
    root: &Path,
    action: &str,
    name: &str,
    version: u32,
    digest: Digest,
    source: &str,
    signature: &str,
) -> Result<(), PluginError> {
    let mut log = read(root)?;
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    log.entries.push(AuditEntry {
        at,
        action: action.to_string(),
        name: name.to_string(),
        version,
        digest,
        source: source.to_string(),
        signature: signature.to_string(),
    });
    fs::create_dir_all(root).map_err(|error| PluginError::io("create", root, error))?;
    let path = root.join(AUDIT_FILE);
    let text = toml::to_string_pretty(&log).map_err(|error| PluginError::Audit {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))
}

pub(crate) fn list(root: &Path, limit: usize) -> Result<Vec<AuditEntry>, PluginError> {
    let log = read(root)?;
    let start = log.entries.len().saturating_sub(limit);
    Ok(log.entries[start..].to_vec())
}
