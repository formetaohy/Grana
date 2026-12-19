use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use grana_plugin_api::Digest;
use serde::{Deserialize, Serialize};

use crate::registry::PluginError;

pub(crate) const EXTENSION: &str = ".index.toml";

const FORMAT: u32 = 1;

const SIGNATURE_SUFFIX: &str = ".sig.toml";

const STATE_FILE: &str = "index-state.toml";

const STATE_FORMAT: u32 = 1;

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
    revision: u64,
    #[serde(default, rename = "plugin")]
    plugins: Vec<IndexPlugin>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptedIndex {
    channel: String,
    origin: String,
    revision: u64,
    digest: Digest,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateFile {
    format: u32,
    #[serde(default, rename = "accepted")]
    accepted: Vec<AcceptedIndex>,
}

enum Base {
    Local(PathBuf),
    Remote(String),
}

pub(crate) struct Index {
    origin: String,
    revision: u64,
    digest: Digest,
    plugins: Vec<IndexPlugin>,
}

pub(crate) fn is_index(source: &str) -> bool {
    let clean = source.split(['?', '#']).next().unwrap_or(source);
    clean.ends_with(EXTENSION)
}

fn remote(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://") || source.starts_with("s3://")
}

pub(crate) fn signature_path(index: &Path) -> PathBuf {
    let name = index
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "index".to_string());
    index.with_file_name(format!("{name}{SIGNATURE_SUFFIX}"))
}

fn signature_origin(origin: &str) -> String {
    let clean = origin.split(['?', '#']).next().unwrap_or(origin);
    format!("{clean}{SIGNATURE_SUFFIX}")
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

fn parse_file(origin: &str, bytes: &[u8]) -> Result<(IndexFile, Digest), PluginError> {
    let text = std::str::from_utf8(bytes).map_err(|error| PluginError::Index {
        origin: origin.to_string(),
        detail: format!("the index is not utf-8: {error}"),
    })?;
    let file = toml::from_str::<IndexFile>(text).map_err(|error| PluginError::Index {
        origin: origin.to_string(),
        detail: error.to_string(),
    })?;
    if file.format != FORMAT {
        return Err(PluginError::Index {
            origin: origin.to_string(),
            detail: format!("format {} is not supported", file.format),
        });
    }
    if file.revision == 0 {
        return Err(PluginError::Index {
            origin: origin.to_string(),
            detail: "the index revision must be a positive whole number".to_string(),
        });
    }
    let mut names = BTreeMap::new();
    for plugin in &file.plugins {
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
        for version in &plugin.versions {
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
        }
        names.insert(plugin.name.clone(), ());
    }
    Ok((file, Digest::of(bytes)))
}

pub fn sign_index(source: &Path, key_path: &Path, channel: &str) -> Result<PathBuf, PluginError> {
    let bytes = fs::read(source).map_err(|error| PluginError::io("read", source, error))?;
    let (file, _) = parse_file(&source.display().to_string(), &bytes)?;
    crate::trust::sign_index(source, &bytes, file.revision, key_path, channel)
}

fn read_state(root: &Path) -> Result<StateFile, PluginError> {
    let path = root.join(STATE_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StateFile {
                format: STATE_FORMAT,
                accepted: Vec::new(),
            });
        }
        Err(error) => return Err(PluginError::io("read", &path, error)),
    };
    let file = toml::from_str::<StateFile>(&text).map_err(|error| PluginError::IndexState {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if file.format != STATE_FORMAT {
        return Err(PluginError::IndexState {
            path: path.display().to_string(),
            detail: format!("format {} is not supported", file.format),
        });
    }
    for entry in &file.accepted {
        if !crate::trust::valid_channel(&entry.channel) {
            return Err(PluginError::IndexState {
                path: path.display().to_string(),
                detail: format!("the channel name {} is not a plain name", entry.channel),
            });
        }
        if entry.origin.trim().is_empty() || entry.origin != entry.origin.trim() {
            return Err(PluginError::IndexState {
                path: path.display().to_string(),
                detail: "an accepted index has an empty or padded origin".to_string(),
            });
        }
        if entry.revision == 0 {
            return Err(PluginError::IndexState {
                path: path.display().to_string(),
                detail: "an accepted index has revision 0".to_string(),
            });
        }
    }
    Ok(file)
}

fn write_state(root: &Path, file: &StateFile) -> Result<(), PluginError> {
    fs::create_dir_all(root).map_err(|error| PluginError::io("create", root, error))?;
    let path = root.join(STATE_FILE);
    let text = toml::to_string_pretty(file).map_err(|error| PluginError::IndexState {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))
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
        let (mut file, digest) = parse_file(origin, &bytes)?;
        for plugin in &mut file.plugins {
            for version in &mut plugin.versions {
                version.source = resolve(&base, &version.source);
            }
            plugin.versions.sort_by_key(|version| version.version);
        }
        Ok(Self {
            origin: origin.to_string(),
            revision: file.revision,
            digest,
            plugins: file.plugins,
        })
    }

    fn signature_text(&self) -> Result<Option<String>, PluginError> {
        if remote(&self.origin) {
            let Some(bytes) = crate::source::maybe_download(&signature_origin(&self.origin))?
            else {
                return Ok(None);
            };
            let text = String::from_utf8(bytes).map_err(|error| PluginError::IndexSignature {
                origin: self.origin.clone(),
                detail: format!("the signature is not utf-8: {error}"),
            })?;
            return Ok(Some(text));
        }
        let path = signature_path(Path::new(&self.origin));
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(PluginError::io("read", &path, error)),
        }
    }

    fn accept(&self, root: &Path, channel: &str) -> Result<(), PluginError> {
        let text = self.signature_text()?;
        crate::trust::verify_index(
            root,
            &self.origin,
            text.as_deref(),
            self.digest,
            self.revision,
            channel,
        )?;
        let mut state = read_state(root)?;
        let position = state
            .accepted
            .iter()
            .position(|entry| entry.channel == channel && entry.origin == self.origin);
        match position {
            Some(index) => {
                let entry = &mut state.accepted[index];
                if self.revision < entry.revision {
                    return Err(PluginError::IndexRollback {
                        origin: self.origin.clone(),
                        channel: channel.to_string(),
                        accepted: entry.revision,
                        offered: self.revision,
                    });
                }
                if self.revision == entry.revision {
                    if self.digest != entry.digest {
                        return Err(PluginError::IndexConflict {
                            origin: self.origin.clone(),
                            channel: channel.to_string(),
                            revision: self.revision,
                            accepted: entry.digest,
                            offered: self.digest,
                        });
                    }
                    return Ok(());
                }
                entry.revision = self.revision;
                entry.digest = self.digest;
            }
            None => state.accepted.push(AcceptedIndex {
                channel: channel.to_string(),
                origin: self.origin.clone(),
                revision: self.revision,
                digest: self.digest,
            }),
        }
        write_state(root, &state)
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
    pub(crate) fn load(
        &mut self,
        root: &Path,
        origin: &str,
        channel: &str,
    ) -> Result<&Index, PluginError> {
        if !self.entries.contains_key(origin) {
            let index = Index::load(origin)?;
            index.accept(root, channel)?;
            self.entries.insert(origin.to_string(), index);
        }
        Ok(self.entries.get(origin).expect("the index was loaded"))
    }
}
