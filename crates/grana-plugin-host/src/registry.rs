use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_plugin_api::{Digest, Failure, Manifest, ManifestError, Pinned, Runtime};

use crate::host::{HostError, Plugin};

const DIRECTORY: &str = "plugins";

#[derive(Default)]
pub struct Registry {
    plugins: BTreeMap<String, Arc<Plugin>>,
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
        Ok(Self { plugins })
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

    pub fn digest(&self, name: &str) -> Option<Digest> {
        self.plugins.get(name).map(|plugin| plugin.digest())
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
                    Arc::new(Registry::default())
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
}

#[cfg(test)]
mod tests {
    use super::Registry;

    #[test]
    fn a_directory_without_a_registry_holds_no_plugin() {
        let directory = std::env::temp_dir().join("grana-plugin-registry-empty");
        let registry = Registry::load_dir(&directory).expect("a missing directory is empty");
        assert!(registry.is_empty());
    }
}
