use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use grana_plugin_api::{
    Capabilities, Capability, Digest, Failure, Manifest, ManifestError, Parameter, Parameters,
    Pinned, Runtime,
};
use grana_sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use thiserror::Error;

use crate::compile;
use crate::diagnostic::Diagnostic;
use crate::history;
use crate::host::{HostError, Plugin};
use crate::source;

const DIRECTORY: &str = "plugins";

pub(crate) const DEV_LINK: &str = ".dev-source";

#[derive(Clone)]
pub(crate) enum Location {
    Directory(PathBuf),
    Files { manifest: PathBuf, module: PathBuf },
}

#[derive(Clone)]
struct Installed {
    plugin: Arc<Plugin>,
    location: Location,
}

#[derive(Default)]
struct State {
    plugins: BTreeMap<String, Installed>,
    failures: Vec<Diagnostic>,
    root: Option<PathBuf>,
}

pub struct Registry {
    state: RwLock<State>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            state: RwLock::new(State::default()),
        }
    }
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
    fn of(plugin: &Plugin) -> Self {
        Self::from_manifest(plugin.manifest(), plugin.digest())
    }

    fn from_manifest(manifest: &Manifest, digest: Digest) -> Self {
        Self {
            name: manifest.name.clone(),
            version: manifest.version,
            digest,
            capabilities: manifest.capabilities,
            parameters: manifest.parameters.clone(),
        }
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

#[derive(Debug, Error)]
pub enum PluginError {
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error("the plugin package at {package} {detail}")]
    Package { package: String, detail: String },
    #[error("the plugin source {origin} {detail}")]
    Source { origin: String, detail: String },
    #[error("the plugin {name} digest {actual} does not match the requested {expected}")]
    Digest {
        name: String,
        expected: Digest,
        actual: Digest,
    },
    #[error("failed to build the plugin at {path}: {detail}")]
    Build { path: String, detail: String },
    #[error("the plugin {name} is not installed")]
    Missing { name: String },
    #[error("the plugin package needs a data folder")]
    NoData,
    #[error("the plugin {name} could not be reloaded after the change")]
    Rejected { name: String },
    #[error("the plugin {name} has no earlier version to roll back to")]
    NoHistory { name: String },
    #[error("the plugin {name} has no archived version {version}")]
    NoVersion { name: String, version: u32 },
    #[error("failed to {action} {path}: {detail}")]
    Io {
        action: &'static str,
        path: String,
        detail: String,
    },
}

impl PluginError {
    pub(crate) fn io(action: &'static str, path: &Path, error: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.display().to_string(),
            detail: error.to_string(),
        }
    }

    pub(crate) fn package(source: &Path, detail: impl Into<String>) -> Self {
        Self::Package {
            package: source.display().to_string(),
            detail: detail.into(),
        }
    }
}

fn is_manifest(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(Manifest::EXTENSION))
}

pub(crate) fn manifest_files(directory: &Path) -> Result<Vec<PathBuf>, PluginError> {
    let entries =
        fs::read_dir(directory).map_err(|error| PluginError::io("read", directory, error))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| PluginError::io("read", directory, error))?;
        let path = entry.path();
        if path.is_file() && is_manifest(&path) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

fn resolve_source(source: &Path) -> Result<PathBuf, PluginError> {
    if source.is_file() {
        if is_manifest(source) {
            return Ok(source.to_path_buf());
        }
        return Err(PluginError::package(
            source,
            "is not a .plugin.toml manifest",
        ));
    }
    if source.is_dir() {
        let paths = manifest_files(source)?;
        return match paths.as_slice() {
            [only] => Ok(only.clone()),
            _ => Err(PluginError::package(
                source,
                format!("holds {} plugin manifests instead of one", paths.len()),
            )),
        };
    }
    Err(PluginError::package(
        source,
        "is not a plugin folder or manifest",
    ))
}

fn hidden(root: &Path, kind: &str, label: &str) -> PathBuf {
    let pid = std::process::id();
    let mut index = 0u32;
    loop {
        let path = root.join(format!(".{kind}-{label}-{pid}-{index}"));
        if !path.exists() {
            return path;
        }
        index += 1;
    }
}

pub(crate) fn remove_path(path: &Path) -> Result<(), PluginError> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|error| PluginError::io("remove", path, error))
    } else {
        fs::remove_file(path).map_err(|error| PluginError::io("remove", path, error))
    }
}

fn restore(backups: &[(PathBuf, PathBuf)]) {
    for (original, backup) in backups.iter().rev() {
        let _ = fs::rename(backup, original);
    }
}

fn load_one(
    path: &Path,
    directory: Option<PathBuf>,
    plugins: &mut BTreeMap<String, Installed>,
    failures: &mut Vec<Diagnostic>,
) {
    let loaded = (|| -> Result<(Manifest, Plugin), PluginError> {
        let manifest = Manifest::read(path)?;
        let bytes = manifest.load(path)?;
        let plugin = Plugin::new(manifest.clone(), bytes);
        plugin.validate()?;
        Ok((manifest, plugin))
    })();
    let (manifest, plugin) = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            failures.push(Diagnostic::of(path, &error));
            return;
        }
    };
    let name = manifest.name.clone();
    if plugins.contains_key(&name) {
        failures.push(Diagnostic::duplicate(path, &name));
        return;
    }
    let location = match directory {
        Some(directory) => Location::Directory(directory),
        None => Location::Files {
            manifest: path.to_path_buf(),
            module: manifest.module_path(path),
        },
    };
    plugins.insert(
        name,
        Installed {
            plugin: Arc::new(plugin),
            location,
        },
    );
}

fn scan(root: &Path) -> Result<State, ManifestError> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(State {
                root: Some(root.to_path_buf()),
                ..State::default()
            });
        }
        Err(error) => {
            return Err(ManifestError::Read {
                path: root.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| ManifestError::Read {
            path: root.display().to_string(),
            detail: error.to_string(),
        })?;
        paths.push(entry.path());
    }
    paths.sort();
    let mut plugins = BTreeMap::new();
    let mut failures = Vec::new();
    for path in paths {
        let Some(name) = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            match manifest_files(&path) {
                Ok(found) if found.len() == 1 => {
                    load_one(&found[0], Some(path), &mut plugins, &mut failures);
                }
                Ok(found) => failures.push(Diagnostic::plain(
                    &path,
                    format!(
                        "the folder holds {} plugin manifests instead of one",
                        found.len()
                    ),
                    "keep one plugin manifest per plugin folder",
                )),
                Err(error) => failures.push(Diagnostic::plain(
                    &path,
                    error.to_string(),
                    "check the plugin folder permissions and contents",
                )),
            }
        } else if is_manifest(&path) {
            load_one(&path, None, &mut plugins, &mut failures);
        }
    }
    Ok(State {
        plugins,
        failures,
        root: Some(root.to_path_buf()),
    })
}

fn detach(
    root: &Path,
    location: &Location,
    backups: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), PluginError> {
    match location {
        Location::Directory(directory) => {
            if !directory.exists() {
                return Ok(());
            }
            let label = directory
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "plugin".to_string());
            let backup = hidden(root, "backup", &label);
            fs::rename(directory, &backup)
                .map_err(|error| PluginError::io("move", directory, error))?;
            backups.push((directory.clone(), backup));
            Ok(())
        }
        Location::Files { manifest, module } => {
            for path in [manifest, module] {
                if !path.exists() {
                    continue;
                }
                let label = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "plugin".to_string());
                let backup = hidden(root, "backup", &label);
                if let Err(error) = fs::rename(path, &backup) {
                    restore(backups);
                    backups.clear();
                    return Err(PluginError::io("move", path, error));
                }
                backups.push((path.clone(), backup));
            }
            Ok(())
        }
    }
}

impl Registry {
    pub fn load_dir(directory: &Path) -> Result<Self, ManifestError> {
        Ok(Self {
            state: RwLock::new(scan(directory)?),
        })
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read_or_reset(|_| {})
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write_or_reset(|_| {})
    }

    pub fn inspect(source: &Path) -> Result<Manifest, PluginError> {
        let path = resolve_source(source)?;
        Ok(Manifest::read(&path)?)
    }

    fn checked(
        source: &Path,
        expected: Option<Digest>,
    ) -> Result<(PathBuf, Manifest, Digest), PluginError> {
        let path = resolve_source(source)?;
        let manifest = Manifest::read(&path)?;
        let bytes = manifest.load(&path)?;
        let plugin = Plugin::new(manifest.clone(), bytes);
        plugin.validate()?;
        let digest = plugin.digest();
        if let Some(expected) = expected
            && expected != digest
        {
            return Err(PluginError::Digest {
                name: manifest.name,
                expected,
                actual: digest,
            });
        }
        Ok((path, manifest, digest))
    }

    pub fn check(source: &Path) -> Result<Entry, PluginError> {
        let (_, manifest, digest) = Self::checked(source, None)?;
        Ok(Entry::from_manifest(&manifest, digest))
    }

    pub fn install(&self, source: &Path) -> Result<Entry, PluginError> {
        self.install_inner(source, None, true, None)
    }

    pub fn install_source(
        &self,
        source: &str,
        expected: Option<Digest>,
    ) -> Result<Entry, PluginError> {
        let resolved = source::resolve(source)?;
        self.install_inner(&resolved.path, None, true, expected)
    }

    pub fn dev(&self, source: Option<&Path>) -> Result<Vec<Entry>, PluginError> {
        match source {
            Some(source) => {
                let manifest = resolve_source(source)?;
                let compiled = compile::build(&manifest)?;
                let (path, _, _) = Self::checked(&compiled, None)?;
                let link = fs::canonicalize(&path).unwrap_or(path);
                Ok(vec![self.install_inner(&link, Some(&link), false, None)?])
            }
            None => self.refresh_dev(),
        }
    }

    fn refresh_dev(&self) -> Result<Vec<Entry>, PluginError> {
        let Some(root) = self.read().root.clone() else {
            return Ok(Vec::new());
        };
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(PluginError::io("read", &root, error)),
        };
        let mut linked = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| PluginError::io("read", &root, error))?;
            let directory = entry.path();
            if !directory.is_dir() {
                continue;
            }
            let marker = directory.join(DEV_LINK);
            if !marker.is_file() {
                continue;
            }
            let text = fs::read_to_string(&marker)
                .map_err(|error| PluginError::io("read", &marker, error))?;
            linked.push(text.trim().to_string());
        }
        linked.sort();
        let mut refreshed = Vec::with_capacity(linked.len());
        for source in linked {
            let path = PathBuf::from(&source);
            let compiled = compile::build(&path)?;
            refreshed.push(self.install_inner(&compiled, Some(&compiled), false, None)?);
        }
        Ok(refreshed)
    }

    fn install_inner(
        &self,
        source: &Path,
        link: Option<&Path>,
        record_history: bool,
        expected: Option<Digest>,
    ) -> Result<Entry, PluginError> {
        let (path, manifest, _) = Self::checked(source, expected)?;
        let root = self.read().root.clone().ok_or(PluginError::NoData)?;
        fs::create_dir_all(&root).map_err(|error| PluginError::io("create", &root, error))?;
        let stage = hidden(&root, "install", &manifest.name);
        fs::create_dir(&stage).map_err(|error| PluginError::io("create", &stage, error))?;
        let outcome = (|| -> Result<Entry, PluginError> {
            let manifest_copy = stage.join(format!("{}.plugin.toml", manifest.name));
            let module_copy = stage.join(&manifest.wasm);
            fs::copy(&path, &manifest_copy)
                .map_err(|error| PluginError::io("copy", &path, error))?;
            let module_source = manifest.module_path(&path);
            fs::copy(&module_source, &module_copy)
                .map_err(|error| PluginError::io("copy", &module_source, error))?;
            if let Some(link) = link {
                let marker = stage.join(DEV_LINK);
                fs::write(&marker, link.display().to_string())
                    .map_err(|error| PluginError::io("write", &marker, error))?;
            }
            let staged_manifest = Manifest::read(&manifest_copy)?;
            let staged_bytes = staged_manifest.load(&manifest_copy)?;
            Plugin::new(staged_manifest, staged_bytes).validate()?;
            let destination = root.join(&manifest.name);
            let mut backups = Vec::new();
            let previous = self.read().plugins.get(&manifest.name).map(|held| {
                (
                    held.plugin.manifest().clone(),
                    held.plugin.digest(),
                    held.location.clone(),
                )
            });
            if let Some((_, _, location)) = &previous
                && let Err(error) = detach(&root, location, &mut backups)
            {
                return Err(error);
            }
            if destination.exists() {
                let backup = hidden(&root, "backup", &manifest.name);
                if let Err(error) = fs::rename(&destination, &backup) {
                    restore(&backups);
                    return Err(PluginError::io("move", &destination, error));
                }
                backups.push((destination.clone(), backup));
            }
            if let Err(error) = fs::rename(&stage, &destination) {
                restore(&backups);
                return Err(PluginError::io("place", &destination, error));
            }
            let next = match scan(&root) {
                Ok(next) if next.plugins.contains_key(&manifest.name) => next,
                Ok(_) => {
                    let _ = fs::remove_dir_all(&destination);
                    restore(&backups);
                    return Err(PluginError::Rejected {
                        name: manifest.name.clone(),
                    });
                }
                Err(error) => {
                    let _ = fs::remove_dir_all(&destination);
                    restore(&backups);
                    return Err(PluginError::Manifest(error));
                }
            };
            let recorded = if record_history
                && let Some((old_manifest, old_digest, old_location)) = &previous
            {
                match history::record(&root, old_manifest, *old_digest, old_location, &backups) {
                    Ok(moved) => moved,
                    Err(error) => {
                        let _ = fs::remove_dir_all(&destination);
                        restore(&backups);
                        return Err(error);
                    }
                }
            } else {
                Vec::new()
            };
            let entry = next
                .plugins
                .get(&manifest.name)
                .map(|held| Entry::of(&held.plugin))
                .expect("a scanned installed plugin carries an entry");
            *self.write() = next;
            for (_, backup) in backups {
                if !recorded.contains(&backup) {
                    let _ = remove_path(&backup);
                }
            }
            Ok(entry)
        })();
        if outcome.is_err() {
            let _ = remove_path(&stage);
        }
        outcome
    }

    pub fn rollback(&self, name: &str, version: Option<u32>) -> Result<Entry, PluginError> {
        let (root, active) = {
            let state = self.read();
            let root = state.root.clone().ok_or(PluginError::NoData)?;
            let held = state
                .plugins
                .get(name)
                .ok_or_else(|| PluginError::Missing {
                    name: name.to_string(),
                })?;
            (root, held.plugin.manifest().version)
        };
        let snapshots = history::list(&root, name)?;
        if snapshots.is_empty() {
            return Err(PluginError::NoHistory {
                name: name.to_string(),
            });
        }
        let target = history::select(&snapshots, name, active, version)?.clone();
        let entry = self.install_inner(&target.path, None, true, Some(target.digest))?;
        remove_path(&target.path)?;
        Ok(entry)
    }

    pub fn remove(&self, name: &str) -> Result<(), PluginError> {
        let (root, location) = {
            let state = self.read();
            let root = state.root.clone().ok_or(PluginError::NoData)?;
            let location = state
                .plugins
                .get(name)
                .map(|held| held.location.clone())
                .ok_or_else(|| PluginError::Missing {
                    name: name.to_string(),
                })?;
            (root, location)
        };
        let mut backups = Vec::new();
        detach(&root, &location, &mut backups)?;
        let next = match scan(&root) {
            Ok(next) if !next.plugins.contains_key(name) => next,
            Ok(_) => {
                restore(&backups);
                return Err(PluginError::Rejected {
                    name: name.to_string(),
                });
            }
            Err(error) => {
                restore(&backups);
                return Err(PluginError::Manifest(error));
            }
        };
        *self.write() = next;
        for (_, backup) in backups {
            let _ = remove_path(&backup);
        }
        history::clear(&root, name)?;
        Ok(())
    }

    pub fn reload(&self) -> Result<(), ManifestError> {
        let Some(root) = self.read().root.clone() else {
            return Ok(());
        };
        let next = scan(&root)?;
        *self.write() = next;
        Ok(())
    }

    pub fn get(&self, pinned: &Pinned) -> Result<Arc<Plugin>, HostError> {
        let plugin = {
            let state = self.read();
            let held = state
                .plugins
                .get(pinned.name())
                .ok_or_else(|| HostError::Missing {
                    name: pinned.name().to_string(),
                })?;
            Arc::clone(&held.plugin)
        };
        plugin.pinned(pinned.digest())?;
        Ok(plugin)
    }

    pub fn is_empty(&self) -> bool {
        self.read().plugins.is_empty()
    }

    pub fn names(&self) -> Vec<String> {
        self.read().plugins.keys().cloned().collect()
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.read()
            .plugins
            .values()
            .map(|held| Entry::of(&held.plugin))
            .collect()
    }

    pub fn digest(&self, name: &str) -> Option<Digest> {
        self.read()
            .plugins
            .get(name)
            .map(|held| held.plugin.digest())
    }

    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.read().failures.clone()
    }

    pub fn root(&self) -> Option<PathBuf> {
        self.read().root.clone()
    }

    pub fn installed() -> &'static Arc<Registry> {
        static REGISTRY: OnceLock<Arc<Registry>> = OnceLock::new();
        REGISTRY.get_or_init(|| {
            let root = grana_dir::data().map(|data| data.join(DIRECTORY));
            let state = match root.as_deref().map(scan) {
                Some(Ok(state)) => state,
                Some(Err(error)) => State {
                    plugins: BTreeMap::new(),
                    failures: vec![Diagnostic::plain(
                        root.as_deref().unwrap_or_else(|| Path::new("plugins")),
                        error.to_string(),
                        "check the plugin directory permissions and contents",
                    )],
                    root,
                },
                None => State::default(),
            };
            for diagnostic in &state.failures {
                grana_log::warn!(
                    target: "grana::plugin",
                    path = %diagnostic.path(),
                    hint = %diagnostic.hint(),
                    "{}",
                    diagnostic.reason()
                );
            }
            Arc::new(Registry {
                state: RwLock::new(state),
            })
        })
    }

    pub fn install_runtime() {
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
    use super::*;
    use grana_plugin_api::Runtime;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn package(base: &Path, manifest: &Manifest, bytes: &[u8]) -> PathBuf {
        let directory = base.join(format!("source-{}", manifest.name));
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(format!("{}.plugin.toml", manifest.name)),
            toml::to_string(manifest).unwrap(),
        )
        .unwrap();
        fs::write(directory.join(&manifest.wasm), bytes).unwrap();
        directory
    }

    #[test]
    fn plugin_lifecycle_isolates_failures_and_rolls_back() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("grana-plugin-{}-{nanos}", std::process::id()));
        let root = base.join("plugins");
        let registry = Registry::load_dir(&root).unwrap();
        let manifest = grana_plugin_reference::reference_manifest();
        let source = package(&base, &manifest, grana_plugin_reference::reference_wasm());
        let entry = registry.install(&source).unwrap();
        assert_eq!(entry.name(), "reference");
        let pinned = entry.pinned();
        assert_eq!(
            registry.channel(&pinned, &[1.0, 2.0], &[2.0, 1.0]).unwrap(),
            vec![3.0, 5.0]
        );
        let broken = root.join("broken");
        fs::create_dir_all(&broken).unwrap();
        let mut bad = manifest.clone();
        bad.name = "broken".to_string();
        bad.wasm = "broken.wasm".to_string();
        fs::write(
            broken.join("broken.plugin.toml"),
            toml::to_string(&bad).unwrap(),
        )
        .unwrap();
        fs::write(broken.join("broken.wasm"), b"not wasm").unwrap();
        registry.reload().unwrap();
        assert_eq!(registry.entries().len(), 1);
        assert_eq!(registry.diagnostics().len(), 1);
        let mut update = manifest.clone();
        update.version = 2;
        let failed = package(&base.join("bad"), &update, b"not wasm");
        assert!(registry.install(&failed).is_err());
        assert_eq!(registry.entries()[0].version(), 1);
        assert_eq!(registry.entries()[0].digest(), entry.digest());
        let upgraded = package(
            &base.join("good"),
            &update,
            grana_plugin_reference::reference_wasm(),
        );
        assert_eq!(registry.install(&upgraded).unwrap().version(), 2);
        assert!(matches!(
            registry.install_source(&upgraded.display().to_string(), Some(Digest::of(b"other"))),
            Err(PluginError::Digest { .. })
        ));
        let restored = registry.rollback("reference", None).unwrap();
        assert_eq!(restored.version(), 1);
        assert_eq!(restored.digest(), entry.digest());
        assert_eq!(
            registry
                .channel(&restored.pinned(), &[1.0, 2.0], &[2.0, 1.0])
                .unwrap(),
            vec![3.0, 5.0]
        );
        registry.remove("reference").unwrap();
        assert!(registry.entries().is_empty());
        assert!(registry.channel(&pinned, &[1.0], &[]).is_err());
        fs::remove_dir_all(&base).unwrap();
    }
}
