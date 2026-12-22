use std::path::{Path, PathBuf};

use grana_artifact::checkpoint::Ledger;
use grana_base::fault::Fault;

use super::Task;
use super::discover::DatasetEntry;
use super::resume;

pub(super) const ROOT: &str = ".grana-analyze-checkpoint";
pub(super) const WORK: &str = "work";
pub(super) const SEGMENT: &str = "segment";
pub(super) const MEASURE: &str = "measure";
pub(super) const EXPORT: &str = "export";
pub(super) const SEGMENT_FILE: &str = "segment.grana";
pub(super) const MEASURE_FILE: &str = "measure.toml";
pub(super) const PAGES_FILE: &str = "measure-pages.toml";

pub(super) struct Stages {
    ledger: Ledger,
    directory: PathBuf,
    work: PathBuf,
    stop: PathBuf,
}

impl Stages {
    pub(super) fn open(
        output: &Path,
        dataset: &DatasetEntry,
        task: &Task<'_>,
        resume: bool,
    ) -> Result<Self, Fault> {
        let fingerprint = fingerprint(output, dataset, task);
        let directory = output.join(ROOT).join(dataset.folder());
        let mut ledger =
            Ledger::open(&directory, &directory, &fingerprint, resume).map_err(|error| {
                Fault::Write {
                    path: directory.display().to_string(),
                    detail: error.to_string(),
                }
            })?;
        if !ledger.contains(SEGMENT) {
            ledger.forget(MEASURE).map_err(|error| Fault::Write {
                path: directory.display().to_string(),
                detail: error.to_string(),
            })?;
            ledger.forget(EXPORT).map_err(|error| Fault::Write {
                path: directory.display().to_string(),
                detail: error.to_string(),
            })?;
        } else if !ledger.contains(MEASURE) {
            ledger.forget(EXPORT).map_err(|error| Fault::Write {
                path: directory.display().to_string(),
                detail: error.to_string(),
            })?;
        }
        let work = directory.join(WORK);
        std::fs::create_dir_all(&work).map_err(|error| Fault::Create {
            path: work.display().to_string(),
            detail: error.to_string(),
        })?;
        Ok(Self {
            ledger,
            directory,
            work,
            stop: output.to_path_buf(),
        })
    }

    pub(super) fn discard(output: &Path, dataset: &DatasetEntry) -> Result<(), Fault> {
        let directory = output.join(ROOT).join(dataset.folder());
        match std::fs::remove_dir_all(&directory) {
            Ok(()) => {
                prune_empty(&directory, output);
                Ok(())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Fault::Remove {
                path: directory.display().to_string(),
                detail: error.to_string(),
            }),
        }
    }

    pub(super) fn contains(&self, stage: &str) -> bool {
        self.ledger.contains(stage)
    }

    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(super) fn work(&self) -> &Path {
        &self.work
    }

    pub(super) fn record(&mut self, stage: &str, files: &[PathBuf]) -> Result<(), Fault> {
        self.record_value(stage, None, files)
    }

    pub(super) fn record_value(
        &mut self,
        key: &str,
        value: Option<&str>,
        files: &[PathBuf],
    ) -> Result<(), Fault> {
        self.ledger
            .record(key, value, files)
            .map_err(|error| Fault::Write {
                path: self.directory.display().to_string(),
                detail: error.to_string(),
            })
    }

    pub(super) fn step_records(&self) -> Vec<(String, Option<String>, Vec<String>)> {
        self.ledger
            .records()
            .iter()
            .filter(|record| record.key().starts_with(super::step::PREFIX))
            .map(|record| {
                (
                    record.key().to_string(),
                    record.value().map(str::to_string),
                    record
                        .files()
                        .iter()
                        .map(|file| file.path().to_string())
                        .collect(),
                )
            })
            .collect()
    }

    pub(super) fn retain_step_records(
        &mut self,
        keep: &std::collections::HashSet<String>,
    ) -> Result<(), Fault> {
        self.ledger
            .retain(|key| !key.starts_with(super::step::PREFIX) || keep.contains(key))
            .map_err(|error| Fault::Write {
                path: self.directory.display().to_string(),
                detail: error.to_string(),
            })
    }

    pub(super) fn forget_step_records(&mut self) -> Result<(), Fault> {
        self.ledger
            .retain(|key| !key.starts_with(super::step::PREFIX))
            .map_err(|error| Fault::Write {
                path: self.directory.display().to_string(),
                detail: error.to_string(),
            })
    }

    pub(super) fn complete(&mut self) -> Result<(), Fault> {
        self.ledger.complete().map_err(|error| Fault::Write {
            path: self.directory.display().to_string(),
            detail: error.to_string(),
        })?;
        prune_empty(&self.directory, &self.stop);
        Ok(())
    }
}

fn prune_empty(directory: &Path, stop: &Path) {
    let mut cursor = directory.parent();
    while let Some(path) = cursor {
        if path == stop || !path.starts_with(stop) {
            break;
        }
        if std::fs::remove_dir(path).is_err() {
            break;
        }
        cursor = path.parent();
    }
}

fn fingerprint(output: &Path, dataset: &DatasetEntry, task: &Task<'_>) -> String {
    grana_artifact::plan::Fingerprint::new("analyze-stage")
        .field("protocol", task.digest.to_string())
        .field("effective", task.protocol.digest().to_string())
        .field("build", resume::build())
        .field("project", task.project.to_string())
        .field("channels", task.channels.to_string())
        .field(
            "spacing",
            task.spacing
                .map(|value| format!("{}:{}:{}", value.x(), value.y(), value.z()))
                .unwrap_or_default(),
        )
        .field("output", output.to_string_lossy().as_bytes())
        .field("dataset", dataset.label())
        .field("folder", dataset.folder().to_string_lossy().as_bytes())
        .field("path", dataset.path().to_string_lossy().as_bytes())
        .field("group", dataset.group())
        .field("image_group", dataset.image_group().unwrap_or_default())
        .field("selection", dataset.selection().paths().join("\n"))
        .field("scene", dataset.scene().to_string())
        .field("scenes", dataset.scenes().to_string())
        .field("content", task.evidence.content.hex())
        .field("bytes", task.evidence.bytes.to_string())
        .finish()
}

pub(super) fn files_under(directory: &Path) -> Result<Vec<PathBuf>, Fault> {
    let mut files = Vec::new();
    collect(directory, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), Fault> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(Fault::Read {
                path: directory.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    for entry in entries {
        let entry = entry.map_err(|error| Fault::Read {
            path: directory.display().to_string(),
            detail: error.to_string(),
        })?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| Fault::Read {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
        if kind.is_dir() {
            collect(&path, files)?;
        } else if kind.is_file() {
            files.push(path);
        }
    }
    Ok(())
}
