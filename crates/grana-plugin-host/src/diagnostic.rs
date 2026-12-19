use std::path::Path;

use crate::registry::PluginError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    path: String,
    reason: String,
    hint: &'static str,
}

impl Diagnostic {
    pub(crate) fn of(path: &Path, error: &PluginError) -> Self {
        Self {
            path: path.display().to_string(),
            reason: error.to_string(),
            hint: error.hint(),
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
