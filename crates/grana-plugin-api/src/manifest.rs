use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::digest::Digest;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub name: String,
    pub version: u32,
    pub wasm: String,
    pub limits: Limits,
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Parameters::is_empty")]
    pub parameters: Parameters,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    pub digest: Option<Digest>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Capability {
    Channel,
    Transform,
    Measure,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Parameters {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channel: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transform: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measure: Vec<Parameter>,
}

impl Parameters {
    pub fn is_empty(&self) -> bool {
        self.channel.is_empty() && self.transform.is_empty() && self.measure.is_empty()
    }

    pub fn held(&self, capability: Capability) -> &[Parameter] {
        match capability {
            Capability::Channel => &self.channel,
            Capability::Transform => &self.transform,
            Capability::Measure => &self.measure,
        }
    }

    pub fn defaults(&self, capability: Capability) -> Vec<f32> {
        self.held(capability)
            .iter()
            .map(|parameter| parameter.default)
            .collect()
    }

    fn resolve(&self, capability: Capability, params: &[f32]) -> Result<Vec<f32>, String> {
        let declared = self.held(capability);
        if declared.is_empty() {
            return Ok(params.to_vec());
        }
        if params.len() > declared.len() {
            return Err(format!(
                "it declares {} parameters and {} were given",
                declared.len(),
                params.len()
            ));
        }
        let mut resolved = self.defaults(capability);
        for (index, value) in params.iter().enumerate() {
            let parameter = &declared[index];
            if !value.is_finite() || *value < parameter.minimum || *value > parameter.maximum {
                return Err(format!(
                    "the parameter {} needs a value between {} and {}",
                    parameter.name, parameter.minimum, parameter.maximum
                ));
            }
            resolved[index] = *value;
        }
        Ok(resolved)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    pub default: f32,
    pub minimum: f32,
    pub maximum: f32,
}

impl Parameter {
    pub fn clamp(&self, value: f32) -> f32 {
        value.clamp(self.minimum, self.maximum)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub fuel: u64,
    pub memory_bytes: u64,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Capabilities {
    #[serde(default)]
    pub channel: bool,
    #[serde(default)]
    pub transform: bool,
    #[serde(default)]
    pub measure: bool,
}

pub(crate) fn plain(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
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
    #[error("the plugin module at {path} has digest {actual}, but the manifest pins {expected}")]
    Digest {
        path: String,
        expected: Digest,
        actual: Digest,
    },
    #[error("the plugin manifest schema {detail}")]
    Schema { detail: String },
}

impl Manifest {
    pub const EXTENSION: &'static str = "plugin.toml";

    pub fn schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(Manifest))
            .expect("the plugin manifest schema serializes")
    }

    pub fn schema_named(name: &str) -> Result<serde_json::Value, ManifestError> {
        let schema = Self::schema();
        if name == "Manifest" {
            return Ok(schema);
        }
        let definitions = schema
            .get("$defs")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| ManifestError::Schema {
                detail: "holds no definitions".to_string(),
            })?;
        definitions
            .get(name)
            .cloned()
            .ok_or_else(|| ManifestError::Schema {
                detail: format!("holds no type named {name}"),
            })
    }

    pub fn schema_names() -> Vec<String> {
        let schema = Self::schema();
        let mut names = schema
            .get("$defs")
            .and_then(serde_json::Value::as_object)
            .map(|definitions| definitions.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn schema_text(name: Option<&str>) -> Result<String, ManifestError> {
        let value = match name {
            Some(name) => Self::schema_named(name)?,
            None => Self::schema(),
        };
        serde_json::to_string_pretty(&value).map_err(|error| ManifestError::Schema {
            detail: format!("does not serialize: {error}"),
        })
    }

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
        if self.name != self.name.trim() || !plain(&self.name) {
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
        if !plain(&self.wasm) {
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
        for capability in [
            Capability::Channel,
            Capability::Transform,
            Capability::Measure,
        ] {
            let enabled = match capability {
                Capability::Channel => self.capabilities.channel,
                Capability::Transform => self.capabilities.transform,
                Capability::Measure => self.capabilities.measure,
            };
            let label = match capability {
                Capability::Channel => "channel",
                Capability::Transform => "transform",
                Capability::Measure => "measure",
            };
            let declared = self.parameters.held(capability);
            if !enabled && !declared.is_empty() {
                return Err(invalid(format!(
                    "the plugin {} declares {label} parameters without the {label} capability",
                    self.name
                )));
            }
            let mut seen = std::collections::BTreeSet::new();
            for parameter in declared {
                if parameter.name.trim().is_empty() || parameter.name != parameter.name.trim() {
                    return Err(invalid(format!(
                        "the plugin {} names every {label} parameter",
                        self.name
                    )));
                }
                if !seen.insert(parameter.name.clone()) {
                    return Err(invalid(format!(
                        "the plugin {} declares the {label} parameter {} twice",
                        self.name, parameter.name
                    )));
                }
                if !parameter.default.is_finite()
                    || !parameter.minimum.is_finite()
                    || !parameter.maximum.is_finite()
                    || parameter.minimum >= parameter.maximum
                    || parameter.default < parameter.minimum
                    || parameter.default > parameter.maximum
                {
                    return Err(invalid(format!(
                        "the plugin {} bounds the {label} parameter {} by a range holding its default",
                        self.name, parameter.name
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn parameters(&self, capability: Capability) -> &[Parameter] {
        self.parameters.held(capability)
    }

    pub fn defaults(&self, capability: Capability) -> Vec<f32> {
        self.parameters.defaults(capability)
    }

    pub fn resolve(&self, capability: Capability, params: &[f32]) -> Result<Vec<f32>, String> {
        self.parameters.resolve(capability, params)
    }

    pub fn module_path(&self, manifest: &Path) -> PathBuf {
        manifest
            .parent()
            .expect("a plugin manifest names its directory")
            .join(&self.wasm)
    }

    pub fn load(&self, manifest: &Path) -> Result<Vec<u8>, ManifestError> {
        let path = self.module_path(manifest);
        let bytes = std::fs::read(&path).map_err(|error| ManifestError::Module {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        let actual = Digest::of(&bytes);
        if let Some(expected) = self.digest
            && expected != actual
        {
            return Err(ManifestError::Digest {
                path: path.display().to_string(),
                expected,
                actual,
            });
        }
        Ok(bytes)
    }
}
