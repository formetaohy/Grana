use std::path::{Path, PathBuf};

use grana_core::Spacing;
use grana_format::zarr::Selection;

#[derive(Clone)]
pub enum Source {
    File {
        path: PathBuf,
        series: usize,
        group: Option<String>,
        selection: Selection,
        spacing: Option<Spacing>,
        time_pages: bool,
    },
    Remote {
        url: String,
        series: usize,
        group: Option<String>,
        selection: Selection,
        spacing: Option<Spacing>,
    },
}

impl Source {
    pub fn file(path: PathBuf) -> Self {
        Self::File {
            path,
            series: 0,
            group: None,
            selection: Selection::new(),
            spacing: None,
            time_pages: false,
        }
    }

    pub fn file_series(path: PathBuf, series: usize) -> Self {
        Self::File {
            path,
            series,
            group: None,
            selection: Selection::new(),
            spacing: None,
            time_pages: false,
        }
    }

    pub fn file_group(path: PathBuf, series: usize, group: String) -> Self {
        Self::File {
            path,
            series,
            group: Some(group),
            selection: Selection::new(),
            spacing: None,
            time_pages: false,
        }
    }

    pub fn remote(url: String) -> Self {
        Self::Remote {
            url,
            series: 0,
            group: None,
            selection: Selection::new(),
            spacing: None,
        }
    }

    pub fn remote_series(url: String, series: usize) -> Self {
        Self::Remote {
            url,
            series,
            group: None,
            selection: Selection::new(),
            spacing: None,
        }
    }

    pub fn remote_group(url: String, series: usize, group: String) -> Self {
        Self::Remote {
            url,
            series,
            group: Some(group),
            selection: Selection::new(),
            spacing: None,
        }
    }

    pub fn with_group(mut self, group: Option<String>) -> Self {
        match &mut self {
            Self::File { group: held, .. } | Self::Remote { group: held, .. } => *held = group,
        }
        self
    }

    pub fn with_selection(mut self, selection: Selection) -> Self {
        match &mut self {
            Self::File {
                selection: held, ..
            }
            | Self::Remote {
                selection: held, ..
            } => *held = selection,
        }
        self
    }

    pub fn with_time_pages(mut self, time_pages: bool) -> Self {
        if let Self::File {
            time_pages: held, ..
        } = &mut self
        {
            *held = time_pages;
        }
        self
    }

    pub fn time_pages(&self) -> bool {
        match self {
            Self::File { time_pages, .. } => *time_pages,
            Self::Remote { .. } => false,
        }
    }

    pub fn with_spacing(mut self, spacing: Option<Spacing>) -> Self {
        match &mut self {
            Self::File { spacing: held, .. } | Self::Remote { spacing: held, .. } => {
                *held = spacing
            }
        }
        self
    }

    pub fn series(&self) -> usize {
        match self {
            Self::File { series, .. } | Self::Remote { series, .. } => *series,
        }
    }

    pub fn group(&self) -> Option<&str> {
        match self {
            Self::File { group, .. } | Self::Remote { group, .. } => group.as_deref(),
        }
    }

    pub fn selection(&self) -> &Selection {
        match self {
            Self::File { selection, .. } | Self::Remote { selection, .. } => selection,
        }
    }

    pub fn spacing(&self) -> Option<Spacing> {
        match self {
            Self::File { spacing, .. } | Self::Remote { spacing, .. } => *spacing,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Remote { .. } => None,
            Self::File { path, .. } => Some(path),
        }
    }

    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Remote { url, .. } => Some(url),
            Self::File { .. } => None,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Remote { .. })
    }

    pub fn label(&self) -> String {
        match self {
            Self::File { path, .. } => path
                .file_name()
                .and_then(|name| name.to_str())
                .map_or_else(|| path.display().to_string(), str::to_string),
            Self::Remote { url, .. } => url.clone(),
        }
    }
}
