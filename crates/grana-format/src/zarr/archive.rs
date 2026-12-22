use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::archive::ImageSpec;

use crate::zarr::error::Error;
use crate::zarr::journal::Journal;
use crate::zarr::label::{self, LabelSpec};
use crate::zarr::ozx;
use crate::zarr::write;

static STAGING: AtomicUsize = AtomicUsize::new(0);

pub struct Archive {
    root: PathBuf,
    staging: PathBuf,
    atomic: Option<grana_file::Atomic>,
    cleanup: Option<PathBuf>,
    journal: Option<Journal>,
    archive: bool,
    group: Option<String>,
    version: Option<String>,
    labels: Vec<String>,
}

impl Drop for Archive {
    fn drop(&mut self) {
        if let Some(path) = self.cleanup.take() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

impl Archive {
    pub fn create(path: &Path, expected: u64) -> Result<Self, Error> {
        let archive = ozx::is_archive(path);
        if archive {
            if path.is_dir() {
                return Err(fault(path, "the destination is a folder".to_string()));
            }
            grana_file::require(path, expected).map_err(|error| fault(path, error.to_string()))?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("dataset");
            let staging = path.with_file_name(format!(
                ".{name}.{}-{}.ozx.part",
                std::process::id(),
                STAGING.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&staging)
                .map_err(|error| fault(path, format!("failed to stage the archive: {error}")))?;
            return Ok(Self {
                root: path.to_path_buf(),
                staging: staging.clone(),
                atomic: None,
                cleanup: Some(staging),
                journal: None,
                archive: true,
                group: None,
                version: None,
                labels: Vec::new(),
            });
        }
        if path.is_file() {
            return Err(fault(path, "the destination is a file".to_string()));
        }
        grana_file::require(path, expected).map_err(|error| fault(path, error.to_string()))?;
        let atomic =
            grana_file::Atomic::directory(path).map_err(|error| fault(path, error.to_string()))?;
        let staging = atomic.staging().to_path_buf();
        Ok(Self {
            root: path.to_path_buf(),
            staging,
            atomic: Some(atomic),
            cleanup: None,
            journal: None,
            archive: false,
            group: None,
            version: None,
            labels: Vec::new(),
        })
    }

    pub(crate) fn resumable(path: &Path, expected: u64, journal: Journal) -> Result<Self, Error> {
        let archive = ozx::is_archive(path);
        if archive {
            if path.is_dir() {
                return Err(fault(path, "the destination is a folder".to_string()));
            }
            grana_file::require(path, expected).map_err(|error| fault(path, error.to_string()))?;
            let staging = journal.staging().to_path_buf();
            return Ok(Self {
                root: path.to_path_buf(),
                staging,
                atomic: None,
                cleanup: None,
                journal: Some(journal),
                archive: true,
                group: None,
                version: None,
                labels: Vec::new(),
            });
        }
        if path.is_file() {
            return Err(fault(path, "the destination is a file".to_string()));
        }
        grana_file::require(path, expected).map_err(|error| fault(path, error.to_string()))?;
        let staging = journal.staging().to_path_buf();
        let atomic = grana_file::Atomic::adopt_directory(path, &staging)
            .map_err(|error| fault(path, error.to_string()))?;
        Ok(Self {
            root: path.to_path_buf(),
            staging,
            atomic: Some(atomic),
            cleanup: None,
            journal: Some(journal),
            archive: false,
            group: None,
            version: None,
            labels: Vec::new(),
        })
    }

    pub fn resumed(&self) -> u64 {
        self.journal.as_ref().map_or(0, Journal::resumed)
    }

    pub fn image(&mut self, spec: &mut ImageSpec<'_>) -> Result<(), Error> {
        self.image_budgeted(spec, None)
    }

    pub fn image_budgeted(
        &mut self,
        spec: &mut ImageSpec<'_>,
        memory: Option<u64>,
    ) -> Result<(), Error> {
        spec.check();
        write::build(&self.staging, spec, self.journal.as_ref(), memory)
            .map_err(|detail| fault(&self.root, detail))?;
        if spec.cancelled() {
            return Err(fault(&self.root, write::CANCELLED.to_string()));
        }
        Ok(())
    }

    pub fn labels(&mut self, group: &str, spec: LabelSpec<'_>) -> Result<(), Error> {
        let name = spec.name.to_string();
        let version = label::write_inside(&self.staging, group, spec)
            .map_err(|detail| fault(&self.root, detail))?;
        match &self.version {
            Some(held) => assert_eq!(
                held, &version,
                "every label image of a dataset names one OME-Zarr version"
            ),
            None => self.version = Some(version),
        }
        match &self.group {
            Some(held) => assert_eq!(
                held, group,
                "every label image of a dataset joins one image group"
            ),
            None => self.group = Some(group.to_string()),
        }
        self.labels.push(name);
        Ok(())
    }

    pub fn commit(mut self) -> Result<u64, Error> {
        if let (Some(version), Some(group)) = (&self.version, &self.group) {
            label::write_index(&self.staging, group, version, &self.labels)
                .map_err(|detail| fault(&self.root, detail))?;
        }
        crate::zarr::consolidate::refresh(&self.staging)
            .map_err(|detail| fault(&self.root, detail))?;
        if self.archive {
            let bytes =
                ozx::pack(&self.staging, &self.root).map_err(|detail| fault(&self.root, detail))?;
            if let Some(path) = self.cleanup.take() {
                let _ = std::fs::remove_dir_all(path);
            }
            if let Some(journal) = self.journal.take() {
                journal
                    .complete()
                    .map_err(|error| fault(&self.root, error.to_string()))?;
            }
            return Ok(bytes);
        }
        let atomic = self.atomic.take().expect("the directory archive is open");
        let bytes = grana_file::bytes(atomic.staging()).map_err(|error| {
            fault(
                &self.root,
                format!("failed to measure the written dataset: {error}"),
            )
        })?;
        atomic.commit().map_err(|error| {
            fault(
                &self.root,
                format!("failed to move the dataset into place: {error}"),
            )
        })?;
        if let Some(journal) = self.journal.take() {
            journal
                .complete()
                .map_err(|error| fault(&self.root, error.to_string()))?;
        }
        Ok(bytes)
    }
}

fn fault(path: &Path, detail: String) -> Error {
    Error::Write {
        path: path.display().to_string(),
        detail,
    }
}
