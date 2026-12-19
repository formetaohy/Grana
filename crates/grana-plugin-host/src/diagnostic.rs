use std::path::Path;

use grana_plugin_api::ManifestError;

use crate::host::HostError;
use crate::registry::PluginError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    path: String,
    reason: String,
    hint: &'static str,
}

fn hint(error: &PluginError) -> &'static str {
    match error {
        PluginError::Manifest(ManifestError::Toml { .. }) => {
            "fix the TOML syntax in the plugin manifest"
        }
        PluginError::Manifest(ManifestError::Invalid { .. }) => {
            "fix the manifest field named in the reason"
        }
        PluginError::Manifest(ManifestError::Read { .. }) => {
            "check the manifest path and its permissions"
        }
        PluginError::Manifest(ManifestError::Module { .. }) => {
            "place the module named by `wasm` beside the manifest"
        }
        PluginError::Manifest(ManifestError::Digest { .. }) => {
            "update the manifest digest or reinstall the matching module"
        }
        PluginError::Manifest(ManifestError::Schema { .. }) => {
            "regenerate the manifest from the plugin schema"
        }
        PluginError::Host(HostError::Load { .. }) => {
            "rebuild the module against the plugin WIT world and align its declared capabilities"
        }
        PluginError::Host(HostError::Forbidden { .. }) => {
            "remove unsupported imports; plugins may import only wasi:cli, wasi:io and wasi:clocks"
        }
        PluginError::Host(HostError::Digest { .. }) => {
            "reinstall the module that matches the pinned digest"
        }
        PluginError::Host(HostError::Exhausted { .. } | HostError::Deadline { .. }) => {
            "raise the manifest limits or simplify the plugin workload"
        }
        PluginError::Host(HostError::NotCapable { .. }) => {
            "declare the capability in the manifest and export its interface"
        }
        PluginError::Host(HostError::Guest { .. }) => {
            "fix the plugin behavior described in the reason"
        }
        PluginError::Host(HostError::InvalidOutput { .. }) => {
            "return output with the same shape, finite values and valid identifiers"
        }
        PluginError::Host(HostError::InvalidParameters { .. }) => {
            "check the plugin parameters against the manifest ranges"
        }
        PluginError::Host(HostError::Engine { .. }) => {
            "check the plugin runtime installation and available memory"
        }
        PluginError::Host(HostError::Stopped { .. } | HostError::Missing { .. }) => {
            "reinstall the plugin and retry the operation"
        }
        PluginError::Package { .. } | PluginError::Source { .. } => {
            "provide a plugin folder, manifest, tar.gz package or reachable source"
        }
        PluginError::Build { .. } => {
            "install the wasm32-wasip2 target and fix the reported cargo error"
        }
        PluginError::Digest { .. } => {
            "pass the digest of the module you intend to install or update the manifest"
        }
        PluginError::Io { .. } => "check the plugin directory permissions and disk space",
        PluginError::NoData => "set the grana data directory and reinstall the plugin",
        PluginError::Missing { .. } | PluginError::Rejected { .. } => {
            "inspect the plugin files and reinstall it"
        }
        PluginError::NoHistory { .. } | PluginError::NoVersion { .. } => {
            "install another version first or list the archived snapshots"
        }
    }
}

impl Diagnostic {
    pub(crate) fn of(path: &Path, error: &PluginError) -> Self {
        Self {
            path: path.display().to_string(),
            reason: error.to_string(),
            hint: hint(error),
        }
    }

    pub(crate) fn duplicate(path: &Path, name: &str) -> Self {
        Self {
            path: path.display().to_string(),
            reason: format!("the plugin {name} is declared twice"),
            hint: "remove or rename one of the duplicate plugin manifests",
        }
    }

    pub(crate) fn plain(path: &Path, reason: String, hint: &'static str) -> Self {
        Self {
            path: path.display().to_string(),
            reason,
            hint,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }

    pub fn hint(&self) -> &'static str {
        self.hint
    }
}
