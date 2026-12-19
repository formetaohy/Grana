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

use crate::audit::{self, AuditEntry};
use crate::channel::{self, Channel};
use crate::compile;
use crate::diagnostic::Diagnostic;
use crate::history;
use crate::host::{HostError, Plugin};
use crate::index;
use crate::lock::{self, Lock};
use crate::package;
use crate::source;
use crate::trust::{self, SignatureStatus, TrustedKey};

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
    signature: SignatureStatus,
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
    signature: SignatureStatus,
}

impl Entry {
    fn of(held: &Installed) -> Self {
        Self::from_manifest(
            held.plugin.manifest(),
            held.plugin.digest(),
            held.signature.clone(),
        )
    }

    fn from_manifest(manifest: &Manifest, digest: Digest, signature: SignatureStatus) -> Self {
        Self {
            name: manifest.name.clone(),
            version: manifest.version,
            digest,
            capabilities: manifest.capabilities,
            parameters: manifest.parameters.clone(),
            signature,
        }
    }

    pub fn signature(&self) -> &SignatureStatus {
        &self.signature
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

#[derive(Clone, Debug)]
pub struct UpdateOutcome {
    name: String,
    previous: u32,
    current: u32,
    digest: Digest,
    changed: bool,
    signature: String,
    locked: Option<u32>,
}

impl UpdateOutcome {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn previous(&self) -> u32 {
        self.previous
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn signature(&self) -> &str {
        &self.signature
    }

    pub fn locked(&self) -> Option<u32> {
        self.locked
    }
}

#[derive(Clone, Debug)]
pub struct UpdatePreview {
    name: String,
    previous: u32,
    previous_digest: Digest,
    current: u32,
    digest: Digest,
    changed: bool,
    signature: String,
    locked: Option<u32>,
    source: String,
}

impl UpdatePreview {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn previous(&self) -> u32 {
        self.previous
    }

    pub fn previous_digest(&self) -> Digest {
        self.previous_digest
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn changed(&self) -> bool {
        self.changed
    }

    pub fn signature(&self) -> &str {
        &self.signature
    }

    pub fn locked(&self) -> Option<u32> {
        self.locked
    }

    pub fn source(&self) -> &str {
        &self.source
    }
}

#[derive(Clone, Debug)]
pub struct UpdateBatch {
    previews: Vec<UpdatePreview>,
    outcomes: Vec<UpdateOutcome>,
}

impl UpdateBatch {
    pub fn previews(&self) -> &[UpdatePreview] {
        &self.previews
    }

    pub fn outcomes(&self) -> &[UpdateOutcome] {
        &self.outcomes
    }

    pub fn into_outcomes(self) -> Vec<UpdateOutcome> {
        self.outcomes
    }
}

struct PlannedUpdate {
    name: String,
    previous: u32,
    previous_digest: Digest,
    previous_signature: String,
    current: u32,
    digest: Digest,
    changed: bool,
    signature: String,
    channel: String,
    origin: String,
    resolved: source::Resolved,
    version_requested: bool,
    prior_lock: Option<u32>,
    locked: Option<u32>,
}

impl PlannedUpdate {
    fn preview(&self) -> UpdatePreview {
        UpdatePreview {
            name: self.name.clone(),
            previous: self.previous,
            previous_digest: self.previous_digest,
            current: self.current,
            digest: self.digest,
            changed: self.changed,
            signature: self.signature.clone(),
            locked: self.locked,
            source: self.origin.clone(),
        }
    }
}

struct AppliedUpdate {
    name: String,
    previous: u32,
    previous_digest: Digest,
    previous_signature: String,
    prior_lock: Option<u32>,
    changed: bool,
    origin: String,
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
    #[error("the plugin {name} needs a trusted ed25519 signature: {detail}")]
    Unsigned { name: String, detail: String },
    #[error("the plugin {name} signature is invalid: {detail}")]
    Signature { name: String, detail: String },
    #[error("the plugin {name} is signed by the untrusted key {public_key}")]
    Untrusted { name: String, public_key: String },
    #[error("the plugin {name} channel {channel} is not trusted by the key {key}")]
    Channel {
        name: String,
        channel: String,
        key: String,
    },
    #[error("the plugin {name} is signed for channel {actual}, not the requested {expected}")]
    ChannelMismatch {
        name: String,
        expected: String,
        actual: String,
    },
    #[error("the plugin key {name} is not valid: {detail}")]
    Key { name: String, detail: String },
    #[error("the plugin trust store at {path} is not valid: {detail}")]
    Trust { path: String, detail: String },
    #[error("the plugin trust store holds no key named {name}")]
    UntrustedName { name: String },
    #[error("the plugin audit log at {path} is not valid: {detail}")]
    Audit { path: String, detail: String },
    #[error("the plugin channel file at {path} is not valid: {detail}")]
    Channels { path: String, detail: String },
    #[error("the plugin channel name {name} is not a plain name of at most 64 characters")]
    ChannelName { name: String },
    #[error("the plugin channel {name} needs a non-empty source without padding")]
    ChannelSource { name: String },
    #[error("the plugin channel {name} is not configured")]
    ChannelMissing { name: String },
    #[error("the plugin channel {name} is not configured, so it cannot be removed")]
    NoChannel { name: String },
    #[error("the plugin lock file at {path} is not valid: {detail}")]
    Locks { path: String, detail: String },
    #[error("the plugin {name} version {detail}")]
    Version { name: String, detail: String },
    #[error("the plugin {name} source offers version {actual}, not the requested {requested}")]
    VersionMismatch {
        name: String,
        requested: u32,
        actual: u32,
    },
    #[error("the plugin {name} is not locked to a version")]
    NotLocked { name: String },
    #[error(
        "the plugin {name} is locked to version {locked}, but the source offers version {candidate}"
    )]
    Locked {
        name: String,
        locked: u32,
        candidate: u32,
    },
    #[error("the plugin source holds {actual}, not the requested plugin {expected}")]
    NameMismatch { expected: String, actual: String },
    #[error(
        "the plugin source offers version {candidate}, older than the installed version {installed}"
    )]
    Downgrade {
        name: String,
        installed: u32,
        candidate: u32,
    },
    #[error("the plugin index {origin} is not valid: {detail}")]
    Index { origin: String, detail: String },
    #[error("the plugin index {origin} lists no plugin named {name}")]
    IndexMissing { origin: String, name: String },
    #[error("the plugin index {origin} lists no version {version} of plugin {name}")]
    IndexVersion {
        origin: String,
        name: String,
        version: u32,
    },
    #[error("the plugin index {origin} needs a trusted ed25519 signature")]
    IndexUnsigned { origin: String },
    #[error("the plugin index {origin} signature is invalid: {detail}")]
    IndexSignature { origin: String, detail: String },
    #[error(
        "the plugin index {origin} revision {offered} on channel {channel} is older than the accepted revision {accepted}"
    )]
    IndexRollback {
        origin: String,
        channel: String,
        accepted: u64,
        offered: u64,
    },
    #[error(
        "the plugin index {origin} revision {revision} on channel {channel} carries digest {offered}, not the accepted digest {accepted}"
    )]
    IndexConflict {
        origin: String,
        channel: String,
        revision: u64,
        accepted: Digest,
        offered: Digest,
    },
    #[error("the plugin index state file at {path} is not valid: {detail}")]
    IndexState { path: String, detail: String },
    #[error("the plugin batch update failed and could not roll back {name}: {detail}")]
    Rollback { name: String, detail: String },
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

    pub fn hint(&self) -> &'static str {
        match self {
            Self::Manifest(ManifestError::Toml { .. }) => {
                "fix the TOML syntax in the plugin manifest"
            }
            Self::Manifest(ManifestError::Invalid { .. }) => {
                "fix the manifest field named in the reason"
            }
            Self::Manifest(ManifestError::Read { .. }) => {
                "check the manifest path and its permissions"
            }
            Self::Manifest(ManifestError::Module { .. }) => {
                "place the module named by `wasm` beside the manifest"
            }
            Self::Manifest(ManifestError::Digest { .. }) => {
                "update the manifest digest or reinstall the matching module"
            }
            Self::Manifest(ManifestError::Schema { .. }) => {
                "regenerate the manifest from the plugin schema"
            }
            Self::Host(HostError::Load { .. }) => {
                "rebuild the module against the plugin WIT world and align its declared capabilities"
            }
            Self::Host(HostError::Forbidden { .. }) => {
                "remove unsupported imports; plugins may import only wasi:cli, wasi:io and wasi:clocks"
            }
            Self::Host(HostError::Digest { .. }) => {
                "reinstall the module that matches the pinned digest"
            }
            Self::Host(HostError::Exhausted { .. } | HostError::Deadline { .. }) => {
                "raise the manifest limits or simplify the plugin workload"
            }
            Self::Host(HostError::NotCapable { .. }) => {
                "declare the capability in the manifest and export its interface"
            }
            Self::Host(HostError::Guest { .. }) => {
                "fix the plugin behavior described in the reason"
            }
            Self::Host(HostError::InvalidOutput { .. }) => {
                "return output with the same shape, finite values and valid identifiers"
            }
            Self::Host(HostError::InvalidParameters { .. }) => {
                "check the plugin parameters against the manifest ranges"
            }
            Self::Host(HostError::Engine { .. }) => {
                "check the plugin runtime installation and available memory"
            }
            Self::Host(HostError::Stopped { .. } | HostError::Missing { .. }) => {
                "reinstall the plugin and retry the operation"
            }
            Self::Package { .. } | Self::Source { .. } => {
                "provide a plugin folder, manifest, tar.gz package or reachable source"
            }
            Self::Build { .. } => {
                "install the wasm32-wasip2 target and fix the reported cargo error"
            }
            Self::Digest { .. } => {
                "pass the digest of the module you intend to install or update the manifest"
            }
            Self::Io { .. } => "check the plugin directory permissions and disk space",
            Self::NoData => "set the grana data directory and reinstall the plugin",
            Self::Missing { .. } | Self::Rejected { .. } => {
                "inspect the plugin files and reinstall it"
            }
            Self::NoHistory { .. } | Self::NoVersion { .. } => {
                "install another version first or list the archived snapshots"
            }
            Self::Unsigned { .. } => {
                "sign the package with `grana plugin sign <source> --key <key>` and trust its key with `grana plugin trust add <name> <public-key>`; only local paths may install unsigned when the trust policy allows it"
            }
            Self::Signature { .. } => {
                "re-sign the package with `grana plugin sign <source> --key <key>`; the manifest, module or channel changed after signing"
            }
            Self::Untrusted { .. } => {
                "add the signing key with `grana plugin trust add <name> <public-key>`"
            }
            Self::Channel { .. } => {
                "sign the package for a channel the key trusts or add the channel to the trusted key"
            }
            Self::ChannelMismatch { .. } => {
                "install without --channel or sign the package for the requested channel"
            }
            Self::Key { .. } => {
                "generate a fresh key with `grana plugin keygen <file>` and keep the private key secret"
            }
            Self::Trust { .. } => "fix or remove the plugin trust store file",
            Self::UntrustedName { .. } => "list trusted keys with `grana plugin trust list`",
            Self::Audit { .. } => "fix or remove the plugin audit log file",
            Self::Channels { .. } => "fix or remove the plugin channel file",
            Self::ChannelName { .. } => {
                "use a channel name of letters, digits, hyphens, underscores or dots"
            }
            Self::ChannelSource { .. } => {
                "pass a non-empty plugin folder, manifest, archive or url as the channel source"
            }
            Self::ChannelMissing { .. } => {
                "configure it with `grana plugin channel set <channel> <source>` or pass --source <source>"
            }
            Self::NoChannel { .. } => "list configured channels with `grana plugin channel list`",
            Self::Locks { .. } => "fix or remove the plugin lock file",
            Self::Version { .. } => "pass a positive whole plugin version",
            Self::VersionMismatch { .. } => {
                "point the channel source at the requested version or omit --version"
            }
            Self::NotLocked { .. } => "list locked plugins with `grana plugin lock list`",
            Self::Locked { .. } => {
                "run `grana plugin unlock <name>` before updating, or pass the locked version with --version"
            }
            Self::NameMismatch { .. } => {
                "point the channel source at the package of the named plugin"
            }
            Self::Downgrade { .. } => {
                "install an older package with `grana plugin rollback <name>` or pass --version <version> to pin a downgrade"
            }
            Self::Index { .. } => {
                "fix the plugin index toml; set format = 1, a positive revision, and list plugins with [[plugin]] and versions with [[plugin.version]] fields version, source and digest"
            }
            Self::IndexMissing { .. } => {
                "add the plugin to the index or configure a channel source that lists it"
            }
            Self::IndexVersion { .. } => "add the requested version to the index or omit --version",
            Self::IndexUnsigned { .. } => {
                "sign the index with `grana plugin sign-index <index> --key <key> --channel <channel>` and trust its key with `grana plugin trust add <name> <public-key>`"
            }
            Self::IndexSignature { .. } => {
                "re-sign the index after changing its plugins, revision or channel"
            }
            Self::IndexRollback { .. } | Self::IndexConflict { .. } => {
                "serve an index with a higher revision; remove the plugin index state file only to reset the accepted revision"
            }
            Self::IndexState { .. } => "fix or remove the plugin index state file",
            Self::Rollback { .. } => {
                "inspect the plugin folder and archived snapshots, then reinstall the affected plugin"
            }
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

pub(crate) fn resolve_source(source: &Path) -> Result<PathBuf, PluginError> {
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
    root: Option<&Path>,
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
    let signature = trust::inspect(root, path, &manifest, plugin.digest());
    plugins.insert(
        name,
        Installed {
            plugin: Arc::new(plugin),
            signature,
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
                    load_one(
                        Some(root),
                        &found[0],
                        Some(path),
                        &mut plugins,
                        &mut failures,
                    );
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
            load_one(Some(root), &path, None, &mut plugins, &mut failures);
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

    fn trust_root() -> Option<PathBuf> {
        grana_dir::data().map(|data| data.join(DIRECTORY))
    }

    pub fn check(source: &Path) -> Result<Entry, PluginError> {
        let root = Self::trust_root();
        Self::check_in(root.as_deref(), source)
    }

    pub fn check_in(root: Option<&Path>, source: &Path) -> Result<Entry, PluginError> {
        let (path, manifest, digest) = Self::checked(source, None)?;
        let signature = trust::inspect(root, &path, &manifest, digest);
        Ok(Entry::from_manifest(&manifest, digest, signature))
    }

    fn root_dir(&self) -> Result<PathBuf, PluginError> {
        self.read().root.clone().ok_or(PluginError::NoData)
    }

    pub fn install(&self, source: &Path) -> Result<Entry, PluginError> {
        self.install_prepared(
            source,
            None,
            None,
            false,
            "install",
            &source.display().to_string(),
        )
    }

    pub fn install_source(
        &self,
        source: &str,
        expected: Option<Digest>,
    ) -> Result<Entry, PluginError> {
        self.install_source_in(source, expected, None, "install")
    }

    pub fn install_source_with(
        &self,
        source: &str,
        expected: Option<Digest>,
        channel: Option<&str>,
    ) -> Result<Entry, PluginError> {
        self.install_source_in(source, expected, channel, "install")
    }

    fn install_source_in(
        &self,
        source: &str,
        expected: Option<Digest>,
        channel: Option<&str>,
        action: &str,
    ) -> Result<Entry, PluginError> {
        let resolved = source::resolve(source)?;
        self.install_prepared(
            &resolved.path,
            expected,
            channel,
            resolved.remote,
            action,
            source,
        )
    }

    pub fn import(
        &self,
        archive: &Path,
        expected: Option<Digest>,
        channel: Option<&str>,
    ) -> Result<Entry, PluginError> {
        let source = archive.display().to_string();
        self.install_source_in(&source, expected, channel, "import")
    }

    fn install_prepared(
        &self,
        source: &Path,
        expected: Option<Digest>,
        channel: Option<&str>,
        remote: bool,
        action: &str,
        origin: &str,
    ) -> Result<Entry, PluginError> {
        let path = resolve_source(source)?;
        let manifest = Manifest::read(&path)?;
        let bytes = manifest.load(&path)?;
        let digest = Digest::of(&bytes);
        if let Some(expected) = expected
            && expected != digest
        {
            return Err(PluginError::Digest {
                name: manifest.name,
                expected,
                actual: digest,
            });
        }
        let root = self.root_dir()?;
        let trust = trust::verify(&root, &path, &manifest, digest, channel, remote)?;
        let signature = trust.label();
        Plugin::new(manifest, bytes).validate()?;
        let entry = self.install_inner(source, None, true, Some(digest))?;
        audit::append(
            &root,
            action,
            entry.name(),
            entry.version(),
            entry.digest(),
            origin,
            &signature,
        )?;
        Ok(entry)
    }

    fn signature_at(root: Option<&Path>, manifest_path: &Path) -> String {
        let Ok(manifest) = Manifest::read(manifest_path) else {
            return "unsigned".to_string();
        };
        let Ok(bytes) = manifest.load(manifest_path) else {
            return "unsigned".to_string();
        };
        let digest = Digest::of(&bytes);
        trust::inspect(root, manifest_path, &manifest, digest).label()
    }

    pub fn export(&self, name: &str, output: &Path) -> Result<PathBuf, PluginError> {
        let (root, location, version, digest) = {
            let state = self.read();
            let root = state.root.clone().ok_or(PluginError::NoData)?;
            let held = state
                .plugins
                .get(name)
                .ok_or_else(|| PluginError::Missing {
                    name: name.to_string(),
                })?;
            (
                root,
                held.location.clone(),
                held.plugin.manifest().version,
                held.plugin.digest(),
            )
        };
        let (manifest_path, manifest) = match &location {
            Location::Directory(directory) => {
                let paths = manifest_files(directory)?;
                let [only] = paths.as_slice() else {
                    return Err(PluginError::package(
                        directory,
                        format!("holds {} plugin manifests instead of one", paths.len()),
                    ));
                };
                (only.clone(), Manifest::read(only)?)
            }
            Location::Files { manifest, .. } => (manifest.clone(), Manifest::read(manifest)?),
        };
        let signature = self
            .read()
            .plugins
            .get(name)
            .map(|held| held.signature.label())
            .unwrap_or_else(|| "unsigned".to_string());
        package::export(&manifest_path, &manifest.wasm, output)?;
        audit::append(
            &root,
            "export",
            name,
            version,
            digest,
            &output.display().to_string(),
            &signature,
        )?;
        Ok(output.to_path_buf())
    }

    pub fn trust_add(
        &self,
        name: &str,
        public_key: &str,
        channels: &[String],
    ) -> Result<TrustedKey, PluginError> {
        let root = self.root_dir()?;
        trust::add(&root, name, public_key, channels)
    }

    pub fn trust_remove(&self, name: &str) -> Result<(), PluginError> {
        let root = self.root_dir()?;
        trust::remove(&root, name)
    }

    pub fn trust_list(&self) -> Result<Vec<TrustedKey>, PluginError> {
        let root = self.root_dir()?;
        trust::list(&root)
    }

    pub fn trust_policy(&self) -> Result<trust::TrustPolicy, PluginError> {
        let root = self.root_dir()?;
        trust::policy(&root)
    }

    pub fn audit(&self, limit: usize) -> Result<Vec<AuditEntry>, PluginError> {
        let root = self.root_dir()?;
        audit::list(&root, limit)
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
            let signature = trust::signature_path(&path);
            if signature.is_file() {
                let signature_copy = stage.join(trust::SIGNATURE_FILE);
                fs::copy(&signature, &signature_copy)
                    .map_err(|error| PluginError::io("copy", &signature, error))?;
            }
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
                .map(Entry::of)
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
        let signature = manifest_files(&target.path)
            .ok()
            .and_then(|paths| paths.into_iter().next())
            .map(|path| Self::signature_at(Some(&root), &path))
            .unwrap_or_else(|| "unsigned".to_string());
        let origin = target.path.display().to_string();
        let entry = self.install_inner(&target.path, None, true, Some(target.digest))?;
        remove_path(&target.path)?;
        audit::append(
            &root,
            "rollback",
            entry.name(),
            entry.version(),
            entry.digest(),
            &origin,
            &signature,
        )?;
        Ok(entry)
    }

    pub fn remove(&self, name: &str) -> Result<(), PluginError> {
        let (root, location, version, digest, signature) = {
            let state = self.read();
            let root = state.root.clone().ok_or(PluginError::NoData)?;
            let held = state
                .plugins
                .get(name)
                .ok_or_else(|| PluginError::Missing {
                    name: name.to_string(),
                })?;
            (
                root,
                held.location.clone(),
                held.plugin.manifest().version,
                held.plugin.digest(),
                held.signature.label(),
            )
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
        audit::append(&root, "remove", name, version, digest, "", &signature)?;
        Ok(())
    }

    pub fn channel_set(&self, name: &str, source: &str) -> Result<Channel, PluginError> {
        let root = self.root_dir()?;
        channel::set(&root, name, source)
    }

    pub fn channel_remove(&self, name: &str) -> Result<(), PluginError> {
        let root = self.root_dir()?;
        channel::remove(&root, name)
    }

    pub fn channel_list(&self) -> Result<Vec<Channel>, PluginError> {
        let root = self.root_dir()?;
        channel::list(&root)
    }

    pub fn lock_set(&self, name: &str, version: Option<u32>) -> Result<Lock, PluginError> {
        let root = self.root_dir()?;
        let version = match version {
            Some(version) => version,
            None => self.entry(name)?.version(),
        };
        lock::set(&root, name, version)
    }

    pub fn lock_remove(&self, name: &str) -> Result<(), PluginError> {
        let root = self.root_dir()?;
        lock::remove(&root, name)
    }

    pub fn lock_list(&self) -> Result<Vec<Lock>, PluginError> {
        let root = self.root_dir()?;
        lock::list(&root)
    }

    pub fn update(
        &self,
        name: Option<&str>,
        channel: Option<&str>,
        version: Option<u32>,
        source: Option<&str>,
        archive: Option<&Path>,
    ) -> Result<Vec<UpdateOutcome>, PluginError> {
        Ok(self
            .update_batch(name, channel, version, source, archive)?
            .into_outcomes())
    }

    pub fn preview_update(
        &self,
        name: Option<&str>,
        channel: Option<&str>,
        version: Option<u32>,
        source: Option<&str>,
        archive: Option<&Path>,
    ) -> Result<Vec<UpdatePreview>, PluginError> {
        let plans = self.plan_update(name, channel, version, source, archive)?;
        Ok(plans.iter().map(PlannedUpdate::preview).collect())
    }

    pub fn update_batch(
        &self,
        name: Option<&str>,
        channel: Option<&str>,
        version: Option<u32>,
        source: Option<&str>,
        archive: Option<&Path>,
    ) -> Result<UpdateBatch, PluginError> {
        let root = self.root_dir()?;
        let plans = self.plan_update(name, channel, version, source, archive)?;
        let previews = plans.iter().map(PlannedUpdate::preview).collect();
        let outcomes = self.apply_update(&root, plans)?;
        Ok(UpdateBatch { previews, outcomes })
    }

    fn plan_update(
        &self,
        name: Option<&str>,
        channel: Option<&str>,
        version: Option<u32>,
        source_override: Option<&str>,
        archive: Option<&Path>,
    ) -> Result<Vec<PlannedUpdate>, PluginError> {
        if archive.is_some() && source_override.is_some() {
            return Err(PluginError::ChannelSource {
                name: "update".to_string(),
            });
        }
        let root = self.root_dir()?;
        let targets = match name {
            Some(name) => vec![name.to_string()],
            None => match archive
                .map(|path| path.display().to_string())
                .or_else(|| source_override.map(str::to_string))
            {
                Some(origin) if index::is_index(&origin) => {
                    self.read().plugins.keys().cloned().collect()
                }
                Some(origin) => {
                    let resolved = source::resolve(&origin)?;
                    let path = resolve_source(&resolved.path)?;
                    vec![Manifest::read(&path)?.name]
                }
                None => self.read().plugins.keys().cloned().collect(),
            },
        };
        let mut indexes = index::Cache::default();
        let mut plans = Vec::with_capacity(targets.len());
        for name in targets {
            let (installed_version, installed_digest, installed_channel, installed_signature) = {
                let state = self.read();
                let held = state
                    .plugins
                    .get(&name)
                    .ok_or_else(|| PluginError::Missing { name: name.clone() })?;
                (
                    held.plugin.manifest().version,
                    held.plugin.digest(),
                    held.signature.channel().map(str::to_string),
                    held.signature.label(),
                )
            };
            let channel = channel
                .map(str::to_string)
                .or(installed_channel)
                .unwrap_or_else(|| "stable".to_string());
            let origin = match (archive, source_override) {
                (Some(path), _) => path.display().to_string(),
                (None, Some(source)) => source.to_string(),
                (None, None) => channel::get(&root, &channel)?
                    .map(|configured| configured.source().to_string())
                    .ok_or_else(|| PluginError::ChannelMissing {
                        name: channel.clone(),
                    })?,
            };
            let (resolved, manifest, digest, signature) = if index::is_index(&origin) {
                let selected = {
                    let index = indexes.load(&root, &origin, &channel)?;
                    index.select(&name, version)?.clone()
                };
                let resolved = source::resolve(selected.source())?;
                let path = resolve_source(&resolved.path)?;
                let manifest = Manifest::read(&path)?;
                if manifest.name != name {
                    return Err(PluginError::NameMismatch {
                        expected: name,
                        actual: manifest.name,
                    });
                }
                if manifest.version != selected.version() {
                    return Err(PluginError::VersionMismatch {
                        name,
                        requested: selected.version(),
                        actual: manifest.version,
                    });
                }
                let bytes = manifest.load(&path)?;
                let digest = Digest::of(&bytes);
                if digest != selected.digest() {
                    return Err(PluginError::Digest {
                        name,
                        expected: selected.digest(),
                        actual: digest,
                    });
                }
                let trust = trust::verify(&root, &path, &manifest, digest, Some(&channel), true)?;
                (resolved, manifest, digest, trust.label())
            } else {
                let resolved = source::resolve(&origin)?;
                let path = resolve_source(&resolved.path)?;
                let manifest = Manifest::read(&path)?;
                if manifest.name != name {
                    return Err(PluginError::NameMismatch {
                        expected: name,
                        actual: manifest.name,
                    });
                }
                let bytes = manifest.load(&path)?;
                let digest = Digest::of(&bytes);
                let trust = trust::verify(&root, &path, &manifest, digest, Some(&channel), true)?;
                if let Some(requested) = version
                    && manifest.version != requested
                {
                    return Err(PluginError::VersionMismatch {
                        name,
                        requested,
                        actual: manifest.version,
                    });
                }
                (resolved, manifest, digest, trust.label())
            };
            let locked = lock::get(&root, &name)?;
            if version.is_none()
                && let Some(held) = &locked
                && manifest.version != held.version()
            {
                return Err(PluginError::Locked {
                    name,
                    locked: held.version(),
                    candidate: manifest.version,
                });
            }
            if manifest.version < installed_version && version.is_none() {
                return Err(PluginError::Downgrade {
                    name,
                    installed: installed_version,
                    candidate: manifest.version,
                });
            }
            let changed = manifest.version != installed_version || digest != installed_digest;
            let prior_lock = locked.as_ref().map(Lock::version);
            let preview_locked = match version {
                Some(_) => Some(manifest.version),
                None => prior_lock,
            };
            plans.push(PlannedUpdate {
                name,
                previous: installed_version,
                previous_digest: installed_digest,
                previous_signature: installed_signature,
                current: manifest.version,
                digest,
                changed,
                signature,
                channel,
                origin,
                resolved,
                version_requested: version.is_some(),
                prior_lock,
                locked: preview_locked,
            });
        }
        Ok(plans)
    }

    fn apply_update(
        &self,
        root: &Path,
        plans: Vec<PlannedUpdate>,
    ) -> Result<Vec<UpdateOutcome>, PluginError> {
        let mut outcomes = Vec::with_capacity(plans.len());
        let mut applied: Vec<AppliedUpdate> = Vec::new();
        for plan in plans {
            if plan.changed {
                let entry = match self.install_candidate(root, &plan) {
                    Ok(entry) => entry,
                    Err(error) => return Err(self.fail(root, &applied, error)),
                };
                applied.push(AppliedUpdate {
                    name: plan.name.clone(),
                    previous: plan.previous,
                    previous_digest: plan.previous_digest,
                    previous_signature: plan.previous_signature.clone(),
                    prior_lock: plan.prior_lock,
                    changed: true,
                    origin: plan.origin.clone(),
                });
                if let Err(error) = audit::append(
                    root,
                    "update",
                    entry.name(),
                    entry.version(),
                    entry.digest(),
                    &plan.origin,
                    &plan.signature,
                ) {
                    return Err(self.fail(root, &applied, error));
                }
                if plan.version_requested
                    && let Err(error) = lock::set(root, &plan.name, entry.version())
                {
                    return Err(self.fail(root, &applied, error));
                }
                outcomes.push(UpdateOutcome {
                    name: entry.name().to_string(),
                    previous: plan.previous,
                    current: entry.version(),
                    digest: entry.digest(),
                    changed: true,
                    signature: plan.signature,
                    locked: lock::get(root, &plan.name)?.map(|held| held.version()),
                });
            } else {
                if plan.version_requested && plan.prior_lock != Some(plan.current) {
                    if let Err(error) = lock::set(root, &plan.name, plan.current) {
                        return Err(self.fail(root, &applied, error));
                    }
                    applied.push(AppliedUpdate {
                        name: plan.name.clone(),
                        previous: plan.previous,
                        previous_digest: plan.previous_digest,
                        previous_signature: plan.previous_signature,
                        prior_lock: plan.prior_lock,
                        changed: false,
                        origin: plan.origin,
                    });
                }
                let locked = lock::get(root, &plan.name)?.map(|held| held.version());
                outcomes.push(UpdateOutcome {
                    name: plan.name,
                    previous: plan.previous,
                    current: plan.current,
                    digest: plan.digest,
                    changed: false,
                    signature: plan.signature,
                    locked,
                });
            }
        }
        Ok(outcomes)
    }

    fn install_candidate(&self, root: &Path, plan: &PlannedUpdate) -> Result<Entry, PluginError> {
        let path = resolve_source(&plan.resolved.path)?;
        let manifest = Manifest::read(&path)?;
        if manifest.name != plan.name {
            return Err(PluginError::NameMismatch {
                expected: plan.name.clone(),
                actual: manifest.name,
            });
        }
        let bytes = manifest.load(&path)?;
        let digest = Digest::of(&bytes);
        if digest != plan.digest {
            return Err(PluginError::Digest {
                name: plan.name.clone(),
                expected: plan.digest,
                actual: digest,
            });
        }
        trust::verify(root, &path, &manifest, digest, Some(&plan.channel), true)?;
        self.install_inner(&plan.resolved.path, None, true, Some(plan.digest))
    }

    fn fail(&self, root: &Path, applied: &[AppliedUpdate], error: PluginError) -> PluginError {
        match self.rollback_batch(root, applied) {
            None => error,
            Some((name, detail)) => PluginError::Rollback {
                name,
                detail: format!("{error}; {detail}"),
            },
        }
    }

    fn rollback_batch(&self, root: &Path, applied: &[AppliedUpdate]) -> Option<(String, String)> {
        let mut failures = Vec::new();
        for item in applied.iter().rev() {
            if item.changed {
                match self.restore_snapshot(root, &item.name, item.previous, item.previous_digest) {
                    Ok(()) => {
                        if let Err(error) = audit::append(
                            root,
                            "rollback",
                            &item.name,
                            item.previous,
                            item.previous_digest,
                            &item.origin,
                            &item.previous_signature,
                        ) {
                            failures.push((item.name.clone(), error.to_string()));
                        }
                    }
                    Err(error) => failures.push((item.name.clone(), error.to_string())),
                }
            }
            let restored = match item.prior_lock {
                Some(version) => lock::set(root, &item.name, version).map(|_| ()),
                None => match lock::remove(root, &item.name) {
                    Ok(()) => Ok(()),
                    Err(PluginError::NotLocked { .. }) => Ok(()),
                    Err(error) => Err(error),
                },
            };
            if let Err(error) = restored {
                failures.push((item.name.clone(), error.to_string()));
            }
        }
        let (first, _) = failures.first()?.clone();
        let detail = failures
            .iter()
            .map(|(name, detail)| format!("{name}: {detail}"))
            .collect::<Vec<_>>()
            .join("; ");
        Some((first, detail))
    }

    fn restore_snapshot(
        &self,
        root: &Path,
        name: &str,
        version: u32,
        digest: Digest,
    ) -> Result<(), PluginError> {
        let snapshots = history::list(root, name)?;
        let target = snapshots
            .iter()
            .rev()
            .find(|snapshot| snapshot.version == version && snapshot.digest == digest)
            .ok_or_else(|| PluginError::NoVersion {
                name: name.to_string(),
                version,
            })?;
        let path = target.path.clone();
        let target_digest = target.digest;
        self.install_inner(&path, None, true, Some(target_digest))?;
        remove_path(&path)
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
        self.read().plugins.values().map(Entry::of).collect()
    }

    pub fn entry(&self, name: &str) -> Result<Entry, PluginError> {
        self.read()
            .plugins
            .get(name)
            .map(Entry::of)
            .ok_or_else(|| PluginError::Missing {
                name: name.to_string(),
            })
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

    #[test]
    fn plugin_channels_updates_locks_and_offline_refresh() {
        use crate::trust::{generate_key, sign_package};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "grana-plugin-update-{}-{nanos}",
            std::process::id()
        ));
        let root = base.join("plugins");
        let registry = Registry::load_dir(&root).unwrap();
        let key = base.join("key.toml");
        let public = generate_key(&key).unwrap();
        registry
            .trust_add("alice", &public, &["stable".to_string()])
            .unwrap();
        let manifest = grana_plugin_reference::reference_manifest();
        let source_v1 = package(
            &base.join("v1"),
            &manifest,
            grana_plugin_reference::reference_wasm(),
        );
        sign_package(&source_v1, &key, "stable").unwrap();
        let installed = registry
            .install_source_with(&source_v1.display().to_string(), None, Some("stable"))
            .unwrap();
        assert_eq!(installed.version(), 1);
        assert_eq!(installed.signature().key(), Some("alice"));
        assert_eq!(installed.signature().channel(), Some("stable"));
        let checked = Registry::check_in(Some(&root), &source_v1).unwrap();
        assert_eq!(checked.signature().status(), "verified");
        let mut v2 = manifest.clone();
        v2.version = 2;
        let source_v2 = package(
            &base.join("v2"),
            &v2,
            grana_plugin_reference::reference_wasm(),
        );
        sign_package(&source_v2, &key, "stable").unwrap();
        registry
            .channel_set("stable", &source_v2.display().to_string())
            .unwrap();
        let outcomes = registry
            .update(None, Some("stable"), None, None, None)
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].changed());
        assert_eq!(outcomes[0].current(), 2);
        assert_eq!(registry.entry("reference").unwrap().version(), 2);
        let restored = registry.rollback("reference", None).unwrap();
        assert_eq!(restored.version(), 1);
        registry.lock_set("reference", Some(1)).unwrap();
        assert!(matches!(
            registry.update(None, Some("stable"), None, None, None),
            Err(PluginError::Locked {
                locked: 1,
                candidate: 2,
                ..
            })
        ));
        registry.lock_remove("reference").unwrap();
        let updated = registry
            .update(None, Some("stable"), None, None, None)
            .unwrap();
        assert_eq!(updated[0].current(), 2);
        let mut v3 = manifest.clone();
        v3.version = 3;
        let source_v3 = package(
            &base.join("v3"),
            &v3,
            grana_plugin_reference::reference_wasm(),
        );
        sign_package(&source_v3, &key, "stable").unwrap();
        let archive = base.join("reference-3.tar.gz");
        crate::package::export(&source_v3.join("reference.plugin.toml"), &v3.wasm, &archive)
            .unwrap();
        let offline = registry
            .update(
                Some("reference"),
                Some("stable"),
                None,
                None,
                Some(&archive),
            )
            .unwrap();
        assert!(offline[0].changed());
        assert_eq!(offline[0].current(), 3);
        let audit = registry.audit(20).unwrap();
        assert!(audit.iter().any(|held| held.action() == "update"));
        assert!(
            audit
                .iter()
                .filter(|held| held.action() == "update")
                .all(|held| held.signature() == "verified:alice:stable")
        );
        assert_eq!(registry.channel_list().unwrap().len(), 1);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn plugin_index_previews_updates_and_rolls_back_batch() {
        use crate::trust::{generate_key, sign_package};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("grana-plugin-index-{}-{nanos}", std::process::id()));
        let root = base.join("plugins");
        let registry = Registry::load_dir(&root).unwrap();
        let key = base.join("key.toml");
        let public = generate_key(&key).unwrap();
        registry
            .trust_add("alice", &public, &["stable".to_string()])
            .unwrap();
        let mut reference = grana_plugin_reference::reference_manifest();
        let mut helper = reference.clone();
        helper.name = "helper".to_string();
        helper.wasm = "helper.wasm".to_string();
        let digest = Digest::of(grana_plugin_reference::reference_wasm()).hex();
        let install = |manifest: &Manifest, tag: &str| {
            let source = package(
                &base.join(tag),
                manifest,
                grana_plugin_reference::reference_wasm(),
            );
            sign_package(&source, &key, "stable").unwrap();
            source
        };
        install(&reference, "v1/reference");
        install(&helper, "v1/helper");
        registry
            .install_source_with(
                &base
                    .join("v1/reference/source-reference")
                    .display()
                    .to_string(),
                None,
                Some("stable"),
            )
            .unwrap();
        registry
            .install_source_with(
                &base.join("v1/helper/source-helper").display().to_string(),
                None,
                Some("stable"),
            )
            .unwrap();
        let installed_reference = registry.entry("reference").unwrap();
        let installed_helper = registry.entry("helper").unwrap();
        reference.version = 2;
        helper.version = 2;
        install(&reference, "v2/reference");
        install(&helper, "v2/helper");
        let repo = base.join("repo");
        fs::create_dir_all(&repo).unwrap();
        let index = repo.join("plugins.index.toml");
        let index_text = |revision: u32| {
            format!(
                "format = 1\nrevision = {revision}\n\n[[plugin]]\nname = \"reference\"\n\n[[plugin.version]]\nversion = 2\nsource = \"../v2/reference/source-reference/reference.plugin.toml\"\ndigest = \"{digest}\"\n\n[[plugin]]\nname = \"helper\"\n\n[[plugin.version]]\nversion = 2\nsource = \"../v2/helper/source-helper/helper.plugin.toml\"\ndigest = \"{digest}\"\n"
            )
        };
        fs::write(&index, index_text(2)).unwrap();
        registry
            .channel_set("stable", &index.display().to_string())
            .unwrap();
        assert!(matches!(
            registry.preview_update(None, Some("stable"), None, None, None),
            Err(PluginError::IndexUnsigned { .. })
        ));
        let key_path = base.join("index-key.toml");
        let index_public = generate_key(&key_path).unwrap();
        registry
            .trust_add("indexer", &index_public, &["stable".to_string()])
            .unwrap();
        crate::index::sign_index(&index, &key_path, "stable").unwrap();
        let previews = registry
            .preview_update(None, Some("stable"), None, None, None)
            .unwrap();
        assert_eq!(previews.len(), 2);
        assert!(previews.iter().all(|preview| preview.changed()));
        assert!(previews.iter().all(|preview| preview.current() == 2));
        assert_eq!(registry.entry("reference").unwrap().version(), 1);
        assert_eq!(registry.entry("helper").unwrap().version(), 1);

        let plans = registry
            .plan_update(None, Some("stable"), None, None, None)
            .unwrap();
        let first_name = plans[0].name.clone();
        let first_installed = registry.entry(&first_name).unwrap();
        let last_plan = plans.last().expect("the index plans two plugins");
        let last_manifest = Manifest::read(&last_plan.resolved.path).unwrap();
        let last_module = last_manifest.module_path(&last_plan.resolved.path);
        let original_module = fs::read(&last_module).unwrap();
        fs::write(&last_module, b"broken wasm").unwrap();
        let failed = registry.apply_update(&root, plans);
        assert!(failed.is_err());
        fs::write(&last_module, &original_module).unwrap();
        let restored_reference = registry.entry("reference").unwrap();
        let restored_helper = registry.entry("helper").unwrap();
        assert_eq!(restored_reference.version(), installed_reference.version());
        assert_eq!(restored_reference.digest(), installed_reference.digest());
        assert_eq!(restored_helper.version(), installed_helper.version());
        assert_eq!(restored_helper.digest(), installed_helper.digest());
        let audit = registry.audit(50).unwrap();
        assert!(audit.iter().any(|held| {
            held.action() == "rollback"
                && held.name() == first_name
                && held.version() == first_installed.version()
                && held.digest() == first_installed.digest()
        }));

        let batch = registry
            .update_batch(None, Some("stable"), None, None, None)
            .unwrap();
        assert_eq!(batch.outcomes().len(), 2);
        assert!(batch.outcomes().iter().all(UpdateOutcome::changed));
        assert_eq!(registry.entry("reference").unwrap().version(), 2);
        assert_eq!(registry.entry("helper").unwrap().version(), 2);

        fs::write(&index, index_text(1)).unwrap();
        crate::index::sign_index(&index, &key_path, "stable").unwrap();
        assert!(matches!(
            registry.preview_update(None, Some("stable"), None, None, None),
            Err(PluginError::IndexRollback {
                accepted: 2,
                offered: 1,
                ..
            })
        ));
        fs::write(&index, index_text(2)).unwrap();
        crate::index::sign_index(&index, &key_path, "stable").unwrap();
        let previews = registry
            .preview_update(None, Some("stable"), None, None, None)
            .unwrap();
        assert!(previews.iter().all(|preview| !preview.changed()));

        let mut changed = index_text(2);
        changed.push_str("\n# changed and re-signed at the same revision\n");
        fs::write(&index, changed).unwrap();
        crate::index::sign_index(&index, &key_path, "stable").unwrap();
        assert!(matches!(
            registry.preview_update(None, Some("stable"), None, None, None),
            Err(PluginError::IndexConflict { revision: 2, .. })
        ));

        let mut tampered = index_text(2);
        tampered.push_str("\n# changed without re-signing\n");
        fs::write(&index, tampered).unwrap();
        assert!(matches!(
            registry.preview_update(None, Some("stable"), None, None, None),
            Err(PluginError::IndexSignature { .. })
        ));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn signed_plugin_trust_export_and_import() {
        use crate::trust::{generate_key, sign_package};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "grana-plugin-signed-{}-{nanos}",
            std::process::id()
        ));
        let root = base.join("plugins");
        let registry = Registry::load_dir(&root).unwrap();
        let manifest = grana_plugin_reference::reference_manifest();
        let source = package(&base, &manifest, grana_plugin_reference::reference_wasm());
        let key = base.join("key.toml");
        let public = generate_key(&key).unwrap();
        let signature = sign_package(&source, &key, "stable").unwrap();
        assert!(signature.is_file());
        assert!(matches!(
            registry.install(&source),
            Err(PluginError::Untrusted { .. })
        ));
        registry
            .trust_add("alice", &public, &["stable".to_string()])
            .unwrap();
        assert!(matches!(
            registry.install_source_with(&source.display().to_string(), None, Some("beta")),
            Err(PluginError::ChannelMismatch { .. })
        ));
        let entry = registry
            .install_source_with(&source.display().to_string(), None, Some("stable"))
            .unwrap();
        let archive = base.join("reference.tar.gz");
        registry.export("reference", &archive).unwrap();
        registry.remove("reference").unwrap();
        let imported = registry.import(&archive, None, Some("stable")).unwrap();
        assert_eq!(imported.digest(), entry.digest());
        let audit = registry.audit(10).unwrap();
        assert!(audit.iter().any(|held| {
            held.action() == "install" && held.signature() == "verified:alice:stable"
        }));
        assert!(audit.iter().any(|held| held.action() == "export"));
        assert!(audit.iter().any(|held| held.action() == "remove"));
        assert!(audit.iter().any(|held| held.action() == "import"));
        fs::remove_dir_all(&base).unwrap();
    }
}
