use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::path_text::{PathText, decode};

const LIMIT: usize = 12;
const FILE: &str = "recent.toml";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Image,
    Project,
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Target {
    Path(PathBuf),
    Remote(String),
}

impl Target {
    fn present(&self) -> bool {
        match self {
            Self::Path(path) => !path.as_os_str().is_empty(),
            Self::Remote(url) => !url.trim().is_empty(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    kind: Kind,
    name: String,
    target: Target,
    series: usize,
}

#[derive(Serialize)]
struct Written {
    kind: Kind,
    name: String,
    #[serde(serialize_with = "write_target")]
    target: Target,
    series: usize,
}

#[derive(Serialize)]
#[serde(untagged)]
enum WrittenTarget {
    Text(String),
    Path(PathText),
}

fn write_target<S>(target: &Target, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match target {
        Target::Path(path) => WrittenTarget::Path(PathText::new(path)).serialize(serializer),
        Target::Remote(url) => WrittenTarget::Text(url.clone()).serialize(serializer),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    kind: Kind,
    name: String,
    target: ReadTarget,
    series: usize,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReadTarget {
    Bytes(Vec<u8>),
    Text(String),
}

impl Serialize for Entry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Written {
            kind: self.kind,
            name: self.name.clone(),
            target: self.target.clone(),
            series: self.series,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let read = Read::deserialize(deserializer)?;
        let target = match (read.kind, read.target) {
            (Kind::Remote, ReadTarget::Text(text)) => Target::Remote(text),
            (Kind::Remote, ReadTarget::Bytes(_)) => {
                return Err(de::Error::custom(
                    "a remote recent entry carries path bytes",
                ));
            }
            (Kind::Image | Kind::Project, ReadTarget::Bytes(bytes)) => {
                Target::Path(decode(&bytes).map_err(de::Error::custom)?)
            }
            (Kind::Image | Kind::Project, ReadTarget::Text(_)) => {
                return Err(de::Error::custom(
                    "a local recent entry stores its path as bytes",
                ));
            }
        };
        if !target.present() {
            return Err(de::Error::custom("a recent entry names no target"));
        }
        Ok(Self {
            kind: read.kind,
            name: read.name,
            target,
            series: read.series,
        })
    }
}

impl Entry {
    fn named(kind: Kind, name: &str, target: Target, series: usize) -> Self {
        assert!(
            target.present(),
            "a recent entry names where its dataset lives"
        );
        let name = if name.trim().is_empty() {
            match &target {
                Target::Path(path) => path.display().to_string(),
                Target::Remote(url) => url.clone(),
            }
        } else {
            name.trim().to_string()
        };
        Self {
            kind,
            name,
            target,
            series,
        }
    }

    pub fn image(path: &Path, name: &str, series: usize) -> Self {
        Self::named(Kind::Image, name, Target::Path(path.to_path_buf()), series).located()
    }

    pub fn project(path: &Path) -> Self {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.trim().is_empty())
            .or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.trim().is_empty())
            })
            .unwrap_or_else(|| path.display().to_string());
        Self::named(Kind::Project, &name, Target::Path(path.to_path_buf()), 0).located()
    }

    pub fn remote(url: &str, name: &str, series: usize) -> Self {
        Self::named(Kind::Remote, name, Target::Remote(url.to_string()), series)
    }

    fn located(mut self) -> Self {
        if let Target::Path(path) = &self.target {
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            self.target = Target::Path(absolute);
        }
        self
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn path(&self) -> Option<PathBuf> {
        match &self.target {
            Target::Path(path) => Some(path.clone()),
            Target::Remote(_) => None,
        }
    }

    pub fn url(&self) -> Option<&str> {
        match &self.target {
            Target::Path(_) => None,
            Target::Remote(url) => Some(url),
        }
    }

    fn present(&self) -> bool {
        self.path().is_none_or(|path| path.exists())
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    #[serde(default)]
    entry: Vec<Entry>,
}

#[derive(Default)]
pub struct Recent {
    entries: Vec<Entry>,
    root: Option<PathBuf>,
    blocked: bool,
}

impl Recent {
    pub fn persistent() -> Self {
        let Some(root) = storage() else {
            return Self::default();
        };
        let mut blocked = false;
        let mut entries = Vec::new();
        let stored = match std::fs::read_to_string(&root) {
            Ok(text) => match toml::from_str::<Stored>(&text) {
                Ok(stored) => stored,
                Err(error) => {
                    blocked = true;
                    grana_log::alert!(
                        "the recent list at {} cannot be parsed and will not be overwritten: {error}",
                        root.display()
                    );
                    Stored::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Stored::default(),
            Err(error) => {
                blocked = true;
                grana_log::alert!(
                    "the recent list at {} cannot be read and will not be overwritten: {error}",
                    root.display()
                );
                Stored::default()
            }
        };
        for entry in stored.entry.into_iter().map(Entry::located) {
            if !entry.present()
                || entries.iter().any(|held: &Entry| {
                    held.kind == entry.kind
                        && held.target == entry.target
                        && held.series == entry.series
                })
            {
                continue;
            }
            entries.push(entry);
            if entries.len() == LIMIT {
                break;
            }
        }
        Self {
            entries,
            root: Some(root),
            blocked,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index)
    }

    pub fn record(&mut self, entry: Entry) -> std::io::Result<()> {
        let duplicate = self.entries.iter().position(|held| {
            held.kind == entry.kind && held.target == entry.target && held.series == entry.series
        });
        if let Some(index) = duplicate {
            let held = self.entries.remove(index);
            self.entries.insert(0, held);
            return self.store();
        }
        self.entries.insert(0, entry);
        self.entries.truncate(LIMIT);
        self.store()
    }

    fn store(&self) -> std::io::Result<()> {
        if self.blocked {
            return Err(std::io::Error::other(
                "refusing to overwrite the recent list that could not be read",
            ));
        }
        let Some(root) = self.root.as_ref() else {
            return Err(std::io::Error::other(
                "the system assigns no storage for the recent list",
            ));
        };
        if let Some(parent) = root.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let stored = Stored {
            entry: self.entries.clone(),
        };
        let text = toml::to_string_pretty(&stored)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        grana_file::write(root, text.as_bytes())
    }
}

fn storage() -> Option<PathBuf> {
    grana_dir::data().map(|root| root.join(FILE))
}
