use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    kind: &'static str,
    checkpoint: PathBuf,
    total: u32,
    saved: u32,
    damaged: Vec<u32>,
    orphans: usize,
    stale: bool,
}

impl Recovery {
    pub(crate) fn new(
        kind: &'static str,
        checkpoint: PathBuf,
        total: u32,
        saved: u32,
        damaged: Vec<u32>,
        orphans: usize,
        stale: bool,
    ) -> Self {
        Self {
            kind,
            checkpoint,
            total,
            saved,
            damaged,
            orphans,
            stale,
        }
    }

    pub fn kind(&self) -> &'static str {
        self.kind
    }

    pub fn checkpoint(&self) -> &Path {
        &self.checkpoint
    }

    pub fn total(&self) -> u32 {
        self.total
    }

    pub fn saved(&self) -> u32 {
        self.saved
    }

    pub fn damaged(&self) -> &[u32] {
        &self.damaged
    }

    pub fn orphans(&self) -> usize {
        self.orphans
    }

    pub fn stale(&self) -> bool {
        self.stale
    }

    pub fn damaged_label(&self) -> String {
        if self.damaged.is_empty() {
            "none".to_string()
        } else {
            self.damaged
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        }
    }
}

pub fn diagnose_movie(path: &Path) -> Option<Recovery> {
    crate::frames::diagnose(path)
}

pub fn diagnose_sequence(directory: &Path) -> Option<Recovery> {
    crate::sequence::diagnose(directory)
}
