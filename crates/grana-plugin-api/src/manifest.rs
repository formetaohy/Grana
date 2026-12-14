use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: u32,
    pub wasm: String,
    pub limits: Limits,
    pub capabilities: Capabilities,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub fuel: u64,
    pub memory_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(default)]
    pub channel: bool,
    #[serde(default)]
    pub transform: bool,
    #[serde(default)]
    pub measure: bool,
}

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("the plugin manifest at {path} is not valid toml: {detail}")]
    Toml { path: String, detail: String },
    #[error("the plugin manifest at {path} is not valid: {detail}")]
    Invalid { path: String, detail: String },
    #[error("failed to read the plugin manifest at {path}: {detail}")]
    Read { path: String, detail: String },
    #[error("failed to read the plugin module at {path}: {detail}")]
    Module { path: String, detail: String },
}

impl Manifest {
    pub const EXTENSION: &'static str = "plugin.toml";

    pub fn from_toml(text: &str, origin: &str) -> Result<Self, ManifestError> {
        let manifest: Self = toml::from_str(text).map_err(|error| ManifestError::Toml {
            path: origin.to_string(),
            detail: error.to_string(),
        })?;
        manifest.checked(origin)?;
        Ok(manifest)
    }

    pub fn read(path: &Path) -> Result<Self, ManifestError> {
        let text = std::fs::read_to_string(path).map_err(|error| ManifestError::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        Self::from_toml(&text, &path.display().to_string())
    }

    pub fn checked(&self, origin: &str) -> Result<(), ManifestError> {
        let invalid = |detail: String| ManifestError::Invalid {
            path: origin.to_string(),
            detail,
        };
        if self.name.trim().is_empty() {
            return Err(invalid("a plugin manifest names its plugin".to_string()));
        }
        if self.name != self.name.trim() || self.name.contains(['/', '\\']) {
            return Err(invalid(format!(
                "the plugin name {} is not a plain name",
                self.name
            )));
        }
        if self.version == 0 {
            return Err(invalid(format!(
                "the plugin {} starts at version one",
                self.name
            )));
        }
        if Path::new(&self.wasm).components().count() != 1 {
            return Err(invalid(format!(
                "the module of {} is a plain file name beside its manifest",
                self.name
            )));
        }
        if self.limits.fuel == 0 {
            return Err(invalid(format!(
                "the plugin {} declares a positive fuel limit",
                self.name
            )));
        }
        if self.limits.memory_bytes == 0 {
            return Err(invalid(format!(
                "the plugin {} declares a positive memory limit",
                self.name
            )));
        }
        if !(self.capabilities.channel || self.capabilities.transform || self.capabilities.measure)
        {
            return Err(invalid(format!(
                "the plugin {} declares at least one capability",
                self.name
            )));
        }
        Ok(())
    }

    pub fn module_path(&self, manifest: &Path) -> PathBuf {
        manifest
            .parent()
            .expect("a plugin manifest names its directory")
            .join(&self.wasm)
    }

    pub fn load(&self, manifest: &Path) -> Result<Vec<u8>, ManifestError> {
        let path = self.module_path(manifest);
        std::fs::read(&path).map_err(|error| ManifestError::Module {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Capabilities, Limits, Manifest};

    fn manifest() -> Manifest {
        Manifest {
            name: "reference".to_string(),
            version: 1,
            wasm: "reference.wasm".to_string(),
            limits: Limits {
                fuel: 1_000_000,
                memory_bytes: 1 << 24,
            },
            capabilities: Capabilities {
                channel: true,
                transform: true,
                measure: true,
            },
        }
    }

    #[test]
    fn a_manifest_round_trips_through_toml() {
        let text = toml::to_string(&manifest()).expect("a manifest serializes");
        let parsed = Manifest::from_toml(&text, "reference.plugin.toml").expect("it parses");
        assert_eq!(parsed, manifest());
    }

    #[test]
    fn a_manifest_without_capabilities_is_refused() {
        let mut broken = manifest();
        broken.capabilities = Capabilities::default();
        assert!(broken.checked("x").is_err());
    }

    #[test]
    fn a_manifest_naming_a_module_elsewhere_is_refused() {
        let mut broken = manifest();
        broken.wasm = "../elsewhere.wasm".to_string();
        assert!(broken.checked("x").is_err());
    }

    #[test]
    fn a_zero_limit_is_refused() {
        let mut broken = manifest();
        broken.limits.fuel = 0;
        assert!(broken.checked("x").is_err());
    }
}
