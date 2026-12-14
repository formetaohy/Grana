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
    #[serde(default, skip_serializing_if = "Parameters::is_empty")]
    pub parameters: Parameters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Capability {
    Channel,
    Transform,
    Measure,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
        std::fs::read(&path).map_err(|error| ManifestError::Module {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Capabilities, Capability, Limits, Manifest, Parameter, Parameters};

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
            parameters: Parameters::default(),
        }
    }

    fn declared() -> Manifest {
        let mut manifest = manifest();
        manifest.parameters.channel = vec![
            Parameter {
                name: "gain".to_string(),
                default: 1.0,
                minimum: 0.0,
                maximum: 64.0,
            },
            Parameter {
                name: "offset".to_string(),
                default: 0.0,
                minimum: -64.0,
                maximum: 64.0,
            },
        ];
        manifest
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

    #[test]
    fn a_declared_parameter_round_trips_through_toml() {
        let manifest = declared();
        let text = toml::to_string(&manifest).expect("a manifest serializes");
        let parsed = Manifest::from_toml(&text, "reference.plugin.toml").expect("it parses");
        assert_eq!(parsed, manifest);
        assert_eq!(parsed.defaults(Capability::Channel), vec![1.0, 0.0]);
    }

    #[test]
    fn a_parameter_without_a_bounded_default_is_refused() {
        let mut broken = declared();
        broken.parameters.channel[0].default = 65.0;
        assert!(broken.checked("x").is_err());
        let mut broken = declared();
        broken.parameters.channel[0].minimum = broken.parameters.channel[0].maximum;
        assert!(broken.checked("x").is_err());
        let mut broken = declared();
        broken.parameters.channel[1].name = "gain".to_string();
        assert!(broken.checked("x").is_err());
    }

    #[test]
    fn parameters_without_their_capability_are_refused() {
        let mut broken = declared();
        broken.capabilities.channel = false;
        assert!(broken.checked("x").is_err());
    }

    #[test]
    fn resolution_fills_defaults_and_refuses_out_of_range_values() {
        let manifest = declared();
        assert_eq!(
            manifest
                .resolve(Capability::Channel, &[])
                .expect("defaults fill"),
            vec![1.0, 0.0]
        );
        assert_eq!(
            manifest
                .resolve(Capability::Channel, &[2.5])
                .expect("the given gain is kept"),
            vec![2.5, 0.0]
        );
        assert!(manifest.resolve(Capability::Channel, &[65.0]).is_err());
        assert!(manifest.resolve(Capability::Channel, &[f32::NAN]).is_err());
        assert!(
            manifest
                .resolve(Capability::Channel, &[1.0, 0.0, 0.0])
                .is_err()
        );
        assert_eq!(
            manifest
                .resolve(Capability::Measure, &[3.0, 4.0])
                .expect("an undeclared capability passes its parameters through"),
            vec![3.0, 4.0]
        );
    }
}
