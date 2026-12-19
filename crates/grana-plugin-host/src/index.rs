use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use grana_plugin_api::Digest;
use serde::{Deserialize, Serialize};

use crate::registry::PluginError;

pub(crate) const EXTENSION: &str = ".index.toml";

const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct IndexVersion {
    version: u32,
    source: String,
    digest: Digest,
}

impl IndexVersion {
    pub(crate) fn version(&self) -> u32 {
        self.version
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn digest(&self) -> Digest {
        self.digest
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexPlugin {
    name: String,
    #[serde(default, rename = "version")]
    versions: Vec<IndexVersion>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexFile {
    format: u32,
    #[serde(default, rename = "plugin")]
    plugins: Vec<IndexPlugin>,
}

enum Base {
    Local(PathBuf),
    Remote(String),
}

pub(crate) struct Index {
    origin: String,
    plugins: Vec<IndexPlugin>,
}

pub(crate) fn is_index(source: &str) -> bool {
    let clean = source.split(['?', '#']).next().unwrap_or(source);
    clean.ends_with(EXTENSION)
}

fn remote(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://") || source.starts_with("s3://")
}

fn resolve(base: &Base, source: &str) -> String {
    if remote(source) || source.starts_with("git+") || Path::new(source).is_absolute() {
        return source.to_string();
    }
    match base {
        Base::Local(directory) => directory.join(source).display().to_string(),
        Base::Remote(url) => format!("{url}{source}"),
    }
}

impl Index {
    pub(crate) fn load(origin: &str) -> Result<Self, PluginError> {
        let (bytes, base) = if remote(origin) {
            let bytes = crate::source::download(origin)?;
            let clean = origin.split(['?', '#']).next().unwrap_or(origin);
            let base = clean
                .rsplit_once('/')
                .map(|(base, _)| format!("{base}/"))
                .unwrap_or_default();
            (bytes, Base::Remote(base))
        } else {
            let path = PathBuf::from(origin);
            let bytes = fs::read(&path).map_err(|error| PluginError::io("read", &path, error))?;
            let directory = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            (bytes, Base::Local(directory))
        };
        let text = String::from_utf8(bytes).map_err(|error| PluginError::Index {
            origin: origin.to_string(),
            detail: format!("the index is not utf-8: {error}"),
        })?;
        let mut file = toml::from_str::<IndexFile>(&text).map_err(|error| PluginError::Index {
            origin: origin.to_string(),
            detail: error.to_string(),
        })?;
        if file.format != FORMAT {
            return Err(PluginError::Index {
                origin: origin.to_string(),
                detail: format!("format {} is not supported", file.format),
            });
        }
        let mut names = BTreeMap::new();
        for plugin in &mut file.plugins {
            if !crate::trust::valid_name(&plugin.name) {
                return Err(PluginError::Index {
                    origin: origin.to_string(),
                    detail: format!("the plugin name {} is not a plain name", plugin.name),
                });
            }
            if names.contains_key(&plugin.name) {
                return Err(PluginError::Index {
                    origin: origin.to_string(),
                    detail: format!("the plugin {} is listed twice", plugin.name),
                });
            }
            if plugin.versions.is_empty() {
                return Err(PluginError::Index {
                    origin: origin.to_string(),
                    detail: format!("the plugin {} lists no versions", plugin.name),
                });
            }
            let mut seen = BTreeMap::new();
            for version in &mut plugin.versions {
                if version.version == 0 {
                    return Err(PluginError::Index {
                        origin: origin.to_string(),
                        detail: format!("the plugin {} lists version 0", plugin.name),
                    });
                }
                if seen.insert(version.version, ()).is_some() {
                    return Err(PluginError::Index {
                        origin: origin.to_string(),
                        detail: format!(
                            "the plugin {} lists version {} twice",
                            plugin.name, version.version
                        ),
                    });
                }
                if version.source.trim().is_empty() || version.source != version.source.trim() {
                    return Err(PluginError::Index {
                        origin: origin.to_string(),
                        detail: format!(
                            "the plugin {} version {} has an empty or padded source",
                            plugin.name, version.version
                        ),
                    });
                }
                version.source = resolve(&base, &version.source);
            }
            plugin.versions.sort_by_key(|version| version.version);
            names.insert(plugin.name.clone(), ());
        }
        Ok(Self {
            origin: origin.to_string(),
            plugins: file.plugins,
        })
    }

    pub(crate) fn select(
        &self,
        name: &str,
        version: Option<u32>,
    ) -> Result<&IndexVersion, PluginError> {
        let plugin = self
            .plugins
            .iter()
            .find(|plugin| plugin.name == name)
            .ok_or_else(|| PluginError::IndexMissing {
                origin: self.origin.clone(),
                name: name.to_string(),
            })?;
        match version {
            Some(version) => plugin
                .versions
                .iter()
                .find(|held| held.version == version)
                .ok_or_else(|| PluginError::IndexVersion {
                    origin: self.origin.clone(),
                    name: name.to_string(),
                    version,
                }),
            None => plugin
                .versions
                .iter()
                .max_by_key(|held| held.version)
                .ok_or_else(|| PluginError::IndexMissing {
                    origin: self.origin.clone(),
                    name: name.to_string(),
                }),
        }
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: BTreeMap<String, Index>,
}

impl Cache {
    pub(crate) fn load(&mut self, origin: &str) -> Result<&Index, PluginError> {
        if !self.entries.contains_key(origin) {
            self.entries
                .insert(origin.to_string(), Index::load(origin)?);
        }
        Ok(self.entries.get(origin).expect("the index was loaded"))
    }
}
