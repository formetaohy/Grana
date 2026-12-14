use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_plugin_api::{
    Capabilities, Capability, Digest, Failure, Manifest, ManifestError, Parameter, Parameters,
    Pinned, Runtime,
};

use crate::host::{HostError, Plugin};

const DIRECTORY: &str = "plugins";

#[derive(Default)]
pub struct Registry {
    plugins: BTreeMap<String, Arc<Plugin>>,
    failure: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    name: String,
    version: u32,
    digest: Digest,
    capabilities: Capabilities,
    parameters: Parameters,
}

impl Entry {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    pub fn parameters(&self, capability: Capability) -> &[Parameter] {
        self.parameters.held(capability)
    }

    pub fn defaults(&self, capability: Capability) -> Vec<f32> {
        self.parameters.defaults(capability)
    }

    pub fn pinned(&self) -> Pinned {
        Pinned::new(self.name.clone(), self.digest)
    }
}

impl Registry {
    pub fn load_dir(directory: &Path) -> Result<Self, ManifestError> {
        let mut plugins = BTreeMap::new();
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(ManifestError::Read {
                    path: directory.display().to_string(),
                    detail: error.to_string(),
                });
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| ManifestError::Read {
                path: directory.display().to_string(),
                detail: error.to_string(),
            })?;
            let path = entry.path();
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().ends_with(Manifest::EXTENSION))
            {
                paths.push(path);
            }
        }
        paths.sort();
        for path in paths {
            let parsed = Manifest::read(&path)?;
            let bytes = parsed.load(&path)?;
            let name = parsed.name.clone();
            if plugins.contains_key(&name) {
                return Err(ManifestError::Invalid {
                    path: path.display().to_string(),
                    detail: format!("the plugin {name} is declared twice"),
                });
            }
            plugins.insert(name, Arc::new(Plugin::new(parsed, bytes)));
        }
        Ok(Self {
            plugins,
            failure: None,
        })
    }

    pub fn register(&mut self, manifest: Manifest, bytes: Vec<u8>) {
        self.plugins.insert(
            manifest.name.clone(),
            Arc::new(Plugin::new(manifest, bytes)),
        );
    }

    pub fn get(&self, pinned: &Pinned) -> Result<Arc<Plugin>, HostError> {
        let plugin = self
            .plugins
            .get(pinned.name())
            .ok_or_else(|| HostError::Load {
                name: pinned.name().to_string(),
                detail: "no plugin carries this name".to_string(),
            })?;
        plugin.pinned(pinned.digest())?;
        Ok(Arc::clone(plugin))
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    pub fn names(&self) -> Vec<&str> {
        self.plugins.keys().map(String::as_str).collect()
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.plugins
            .values()
            .map(|plugin| {
                let manifest = plugin.manifest();
                Entry {
                    name: manifest.name.clone(),
                    version: manifest.version,
                    digest: plugin.digest(),
                    capabilities: manifest.capabilities,
                    parameters: manifest.parameters.clone(),
                }
            })
            .collect()
    }

    pub fn digest(&self, name: &str) -> Option<Digest> {
        self.plugins.get(name).map(|plugin| plugin.digest())
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn stopped(detail: String) -> Self {
        Self {
            plugins: BTreeMap::new(),
            failure: Some(detail),
        }
    }

    pub fn installed() -> &'static Arc<Registry> {
        static REGISTRY: OnceLock<Arc<Registry>> = OnceLock::new();
        REGISTRY.get_or_init(|| {
            let directory: Option<PathBuf> = grana_dir::data().map(|data| data.join(DIRECTORY));
            let Some(directory) = directory else {
                return Arc::new(Registry::default());
            };
            match Registry::load_dir(&directory) {
                Ok(registry) => Arc::new(registry),
                Err(error) => {
                    grana_log::error!(target: "grana::plugin", %error, "the plugin registry stopped");
                    Arc::new(Registry::stopped(error.to_string()))
                }
            }
        })
    }

    pub fn install() {
        let registry = Arc::clone(Self::installed());
        if grana_plugin_api::install(registry).is_err() {
            grana_log::error!(
                target: "grana::plugin",
                "the plugin runtime was already installed"
            );
        }
    }
}

impl Runtime for Registry {
    fn channel(
        &self,
        plugin: &Pinned,
        values: &[f32],
        params: &[f32],
    ) -> Result<Vec<f32>, Failure> {
        self.get(plugin)
            .and_then(|plugin| plugin.process_channel(values, params))
            .map_err(HostError::failure)
    }

    fn transform(
        &self,
        plugin: &Pinned,
        spots: &[grana_plugin_api::SpotData],
        params: &[f32],
    ) -> Result<Vec<grana_plugin_api::SpotData>, Failure> {
        self.get(plugin)
            .and_then(|plugin| plugin.transform(spots, params))
            .map_err(HostError::failure)
    }

    fn measure(
        &self,
        plugin: &Pinned,
        rows: &[grana_plugin_api::MeasureRow],
        params: &[f32],
    ) -> Result<Vec<f32>, Failure> {
        self.get(plugin)
            .and_then(|plugin| plugin.measure(rows, params))
            .map_err(HostError::failure)
    }

    fn resolve(
        &self,
        plugin: &Pinned,
        capability: Capability,
        params: &[f32],
    ) -> Result<Vec<f32>, Failure> {
        self.get(plugin)
            .and_then(|plugin| plugin.resolve(capability, params))
            .map_err(HostError::failure)
    }
}

#[cfg(test)]
mod tests {
    use super::Registry;
    use grana_plugin_api::{Capabilities, Digest, Limits, Manifest, Parameters};

    #[test]
    fn a_directory_without_a_registry_holds_no_plugin() {
        let directory = std::env::temp_dir().join("grana-plugin-registry-empty");
        let registry = Registry::load_dir(&directory).expect("a missing directory is empty");
        assert!(registry.is_empty());
    }

    #[test]
    fn the_registry_lists_every_plugin_with_its_capabilities_and_pin() {
        let mut registry = Registry::default();
        registry.register(
            Manifest {
                name: "alpha".to_string(),
                version: 2,
                wasm: "alpha.wasm".to_string(),
                limits: Limits {
                    fuel: 1_000,
                    memory_bytes: 1 << 20,
                },
                capabilities: Capabilities {
                    channel: true,
                    transform: false,
                    measure: true,
                },
                parameters: Parameters::default(),
            },
            b"alpha module".to_vec(),
        );
        registry.register(
            Manifest {
                name: "beta".to_string(),
                version: 1,
                wasm: "beta.wasm".to_string(),
                limits: Limits {
                    fuel: 1_000,
                    memory_bytes: 1 << 20,
                },
                capabilities: Capabilities {
                    channel: false,
                    transform: true,
                    measure: false,
                },
                parameters: Parameters::default(),
            },
            b"beta module".to_vec(),
        );
        let entries = registry.entries();
        assert_eq!(entries.len(), 2);
        let alpha = &entries[0];
        assert_eq!(alpha.name(), "alpha");
        assert_eq!(alpha.version(), 2);
        assert!(alpha.capabilities().channel);
        assert!(alpha.capabilities().measure);
        assert!(!alpha.capabilities().transform);
        assert_eq!(alpha.pinned().name(), "alpha");
        assert_eq!(alpha.pinned().digest(), Digest::of(b"alpha module"));
        assert!(entries[1].capabilities().transform);
        assert!(!entries[1].capabilities().channel);
    }

    #[test]
    fn resolving_parameters_fills_defaults_and_refuses_outside_values() {
        use grana_plugin_api::{Capability, Parameter, Runtime as _};

        let mut registry = Registry::default();
        registry.register(
            Manifest {
                name: "alpha".to_string(),
                version: 1,
                wasm: "alpha.wasm".to_string(),
                limits: Limits {
                    fuel: 1_000,
                    memory_bytes: 1 << 20,
                },
                capabilities: Capabilities {
                    channel: true,
                    transform: false,
                    measure: false,
                },
                parameters: Parameters {
                    channel: vec![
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
                    ],
                    transform: Vec::new(),
                    measure: Vec::new(),
                },
            },
            b"alpha module".to_vec(),
        );
        let pinned = grana_plugin_api::Pinned::new("alpha", Digest::of(b"alpha module"));
        assert_eq!(
            registry
                .resolve(&pinned, Capability::Channel, &[2.5])
                .expect("the given gain is kept and the offset defaults"),
            vec![2.5, 0.0]
        );
        assert!(
            registry
                .resolve(&pinned, Capability::Channel, &[65.0])
                .is_err()
        );
        assert!(
            registry
                .resolve(&pinned, Capability::Channel, &[f32::NAN])
                .is_err()
        );
        assert!(
            registry
                .resolve(&pinned, Capability::Channel, &[1.0, 0.0, 0.0])
                .is_err()
        );
        assert!(registry.resolve(&pinned, Capability::Measure, &[]).is_err());
        let foreign = grana_plugin_api::Pinned::new("alpha", Digest::of(b"another module"));
        assert!(
            registry
                .resolve(&foreign, Capability::Channel, &[1.0])
                .is_err()
        );
    }

    #[test]
    fn a_stopped_registry_keeps_its_failure() {
        let registry = Registry::stopped("the manifest is not valid".to_string());
        assert!(registry.is_empty());
        assert_eq!(registry.failure(), Some("the manifest is not valid"));
        assert_eq!(Registry::default().failure(), None);
    }
}
