use std::path::PathBuf;

use grana_i18n::Language;
use serde::{Deserialize, Serialize};

const FILE: &str = "preferences.toml";

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredLanguage {
    English,
    Chinese,
}

impl From<Language> for StoredLanguage {
    fn from(language: Language) -> Self {
        match language {
            Language::English => Self::English,
            Language::Chinese => Self::Chinese,
        }
    }
}

impl From<StoredLanguage> for Language {
    fn from(language: StoredLanguage) -> Self {
        match language {
            StoredLanguage::English => Language::English,
            StoredLanguage::Chinese => Language::Chinese,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    language: Option<StoredLanguage>,
    #[serde(default)]
    autosave: Option<bool>,
    #[serde(default)]
    budget: Option<u64>,
    #[serde(default)]
    update: Option<StoredUpdate>,
    #[serde(default)]
    s3: Option<grana_net::s3::Config>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct StoredUpdate {
    #[serde(default)]
    check: Option<bool>,
    #[serde(default)]
    last: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preference {
    pub language: Language,
    pub autosave: bool,
    pub budget: Option<u64>,
    pub check: bool,
    pub last: Option<u64>,
    pub unreadable: bool,
    pub s3: grana_net::s3::Config,
}

impl Default for Preference {
    fn default() -> Self {
        Self {
            language: Language::system(),
            autosave: true,
            budget: None,
            check: true,
            last: None,
            unreadable: false,
            s3: grana_net::s3::Config::default(),
        }
    }
}

impl Preference {
    pub(crate) fn load() -> Self {
        let Some(path) = storage() else {
            return Self::default();
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::default();
            }
            Err(error) => {
                grana_log::error!(
                    target: "grana::preference",
                    path = %path.display(),
                    "the preferences file cannot be read ({error}); defaults apply and the file is preserved"
                );
                return Self {
                    unreadable: true,
                    ..Self::default()
                };
            }
        };
        let text = text.trim_start_matches('\u{feff}');
        let Ok(stored) = toml::from_str::<Stored>(text) else {
            grana_log::error!(
                target: "grana::preference",
                path = %path.display(),
                "the preferences file does not decode; defaults apply"
            );
            return Self {
                unreadable: true,
                ..Self::default()
            };
        };
        let update = stored.update.unwrap_or(StoredUpdate {
            check: None,
            last: None,
        });
        Self {
            language: stored.language.map_or_else(Language::system, Into::into),
            autosave: stored.autosave.unwrap_or(true),
            budget: stored.budget.filter(|bytes| *bytes > 0),
            check: update.check.unwrap_or(true),
            last: update.last,
            unreadable: false,
            s3: stored.s3.unwrap_or_default(),
        }
    }

    pub(crate) fn save(&self) -> Result<(), String> {
        if self.unreadable {
            return Err(
                "the preferences file could not be read; refusing to overwrite it".to_string(),
            );
        }
        let Some(path) = storage() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        let s3 = (!self.s3.endpoint.trim().is_empty()
            || !self.s3.region.trim().is_empty()
            || !self.s3.access_key.trim().is_empty()
            || !self.s3.secret_key.trim().is_empty()
            || self
                .s3
                .session_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty()))
        .then(|| self.s3.clone());
        let stored = Stored {
            language: Some(self.language.into()),
            autosave: Some(self.autosave),
            budget: self.budget,
            update: Some(StoredUpdate {
                check: Some(self.check),
                last: self.last,
            }),
            s3,
        };
        let text = toml::to_string_pretty(&stored)
            .map_err(|error| format!("failed to encode the preferences: {error}"))?;
        grana_file::write(&path, text.as_bytes())
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }
}

fn storage() -> Option<PathBuf> {
    grana_dir::data().map(|root| root.join(FILE))
}
