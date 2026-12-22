use std::path::{Path, PathBuf};

use grana_artifact::checkpoint::Ledger;
use grana_base::sync::Mutex;

use crate::zarr::Error;

const FLUSH: usize = 32;
const WORK: &str = "work";

struct Inner {
    ledger: Ledger,
    pending: Vec<(String, PathBuf)>,
    resumed: u64,
    failure: Option<String>,
}

pub(crate) struct Journal {
    directory: PathBuf,
    staging: PathBuf,
    inner: Mutex<Inner>,
}

pub fn directory(output: &Path) -> PathBuf {
    let name = output.file_name().map_or_else(
        || "output".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    output.with_file_name(format!(".{name}.grana-checkpoint"))
}

pub(crate) fn saved(output: &Path, fingerprint: &str) -> usize {
    let directory = directory(output);
    grana_artifact::checkpoint::peek_ledger(&directory, &directory, fingerprint)
        .map_or(0, |report| report.saved())
}

impl Journal {
    pub(crate) fn open(output: &Path, fingerprint: &str, resume: bool) -> Result<Self, Error> {
        let directory = directory(output);
        let ledger =
            Ledger::open(&directory, &directory, fingerprint, resume).map_err(|error| {
                Error::Write {
                    path: output.display().to_string(),
                    detail: error.to_string(),
                }
            })?;
        let staging = directory.join(WORK);
        std::fs::create_dir_all(&staging).map_err(|error| Error::Write {
            path: output.display().to_string(),
            detail: format!(
                "failed to create the checkpoint staging folder {}: {error}",
                staging.display()
            ),
        })?;
        Ok(Self {
            directory,
            staging,
            inner: Mutex::new(Inner {
                ledger,
                pending: Vec::new(),
                resumed: 0,
                failure: None,
            }),
        })
    }

    pub(crate) fn staging(&self) -> &Path {
        &self.staging
    }

    pub(crate) fn resumed(&self) -> u64 {
        self.inner
            .lock_or_reset(|inner| inner.pending.clear())
            .resumed
    }

    pub(crate) fn skip(&self, key: &str) -> bool {
        let mut inner = self.inner.lock_or_reset(|inner| inner.pending.clear());
        if inner.failure.is_some() {
            return false;
        }
        if inner.ledger.contains(key) {
            inner.resumed += 1;
            true
        } else {
            false
        }
    }

    pub(crate) fn record(&self, key: &str, path: &Path) -> Result<(), String> {
        let mut inner = self.inner.lock_or_reset(|inner| inner.pending.clear());
        if let Some(detail) = &inner.failure {
            return Err(detail.clone());
        }
        inner.pending.push((key.to_string(), path.to_path_buf()));
        if inner.pending.len() >= FLUSH {
            Self::flush_locked(&mut inner)?;
        }
        Ok(())
    }

    pub(crate) fn flush(&self) -> Result<(), String> {
        let mut inner = self.inner.lock_or_reset(|inner| inner.pending.clear());
        if let Some(detail) = &inner.failure {
            return Err(detail.clone());
        }
        Self::flush_locked(&mut inner)
    }

    fn flush_locked(inner: &mut Inner) -> Result<(), String> {
        if inner.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut inner.pending);
        for (key, path) in pending {
            if let Err(error) = inner.ledger.record(&key, None, std::slice::from_ref(&path)) {
                let detail = error.to_string();
                inner.failure = Some(detail.clone());
                return Err(detail);
            }
        }
        Ok(())
    }

    pub(crate) fn complete(mut self) -> Result<(), Error> {
        let path = self.directory.display().to_string();
        let inner = self.inner.get_mut().map_err(|error| Error::Write {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        if let Some(detail) = inner.failure.take() {
            return Err(Error::Write { path, detail });
        }
        inner.ledger.complete().map_err(|error| Error::Write {
            path,
            detail: error.to_string(),
        })
    }
}
