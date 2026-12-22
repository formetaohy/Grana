use std::collections::{BTreeMap, BTreeSet};

use crate::zarr::Error;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    children: BTreeMap<String, BTreeSet<String>>,
}

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_paths<I, S>(paths: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut selection = Self::new();
        for path in paths {
            selection.insert(path.as_ref())?;
        }
        Ok(selection)
    }

    pub fn insert(&mut self, path: &str) -> Result<(), Error> {
        let trimmed = path.trim().trim_matches('/');
        if trimmed.is_empty() {
            return Err(Error::Metadata {
                path: path.to_string(),
                detail: "an explicit selection path is empty".to_string(),
            });
        }
        let parts = trimmed.split('/').collect::<Vec<_>>();
        if parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return Err(Error::Metadata {
                path: path.to_string(),
                detail: "an explicit selection path holds an empty or relative segment".to_string(),
            });
        }
        let mut parent = String::new();
        for part in parts {
            self.children
                .entry(parent.clone())
                .or_default()
                .insert(part.to_string());
            parent = if parent.is_empty() {
                part.to_string()
            } else {
                format!("{parent}/{part}")
            };
        }
        Ok(())
    }

    pub fn children(&self, group: &str) -> Option<Vec<String>> {
        let group = group.trim_matches('/');
        self.children
            .get(group)
            .map(|names| names.iter().cloned().collect())
    }

    pub fn paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for (parent, names) in &self.children {
            for name in names {
                if parent.is_empty() {
                    paths.push(name.clone());
                } else {
                    paths.push(format!("{parent}/{name}"));
                }
            }
        }
        paths
    }

    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
}
