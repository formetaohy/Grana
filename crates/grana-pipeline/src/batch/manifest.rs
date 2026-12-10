use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_exec::Cancel;
use grana_i18n::Fault;
use grana_protocol::Protocol;
use grana_report::{ComparisonReport, Quality, comparison_of};
use grana_volume::Fingerprint;

use super::discover::{DatasetEntry, WellKey};
use super::resume;
use super::{Plan, Row};

pub(super) const RUN: &str = "run.toml";

const CORRECTION: &str = "correction.toml";

const FORMAT: u32 = 7;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    format: u32,
    build: String,
    #[serde(with = "super::hash::hex")]
    protocol: u64,
    jobs: usize,
    project: bool,
    channels: bool,
    #[serde(default)]
    artifacts: Vec<String>,
    #[serde(default)]
    artifact_digests: Vec<resume::Artifact>,
    datasets: Vec<RunDataset>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDataset {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stitched: Option<String>,
    group: String,
    title: String,
    scene: usize,
    scenes: usize,
    scene_name: Option<String>,
    well: Option<WellKey>,
    plate: Option<String>,
    folder: String,
    status: String,
    objects: usize,
    detail: String,
    content: Fingerprint,
    bytes: u64,
    modified: Option<u64>,
    #[serde(with = "super::hash::hex")]
    protocol: u64,
    #[serde(default, with = "super::hash::maybe_hex")]
    correction: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    voxel: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    calibration: Option<String>,
    quality: Vec<Quality>,
}

impl Run {
    pub fn build(&self) -> &str {
        &self.build
    }

    pub fn protocol(&self) -> u64 {
        self.protocol
    }

    pub fn jobs(&self) -> usize {
        self.jobs
    }

    pub fn project(&self) -> bool {
        self.project
    }

    pub fn channels(&self) -> bool {
        self.channels
    }

    pub fn datasets(&self) -> &[RunDataset] {
        &self.datasets
    }

    pub fn comparison(&self) -> ComparisonReport {
        comparison_of(
            self.datasets
                .iter()
                .flat_map(|dataset| dataset.quality.iter()),
        )
    }
}

impl RunDataset {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> &str {
        &self.status
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }

    pub fn objects(&self) -> usize {
        self.objects
    }

    pub fn correction(&self) -> Option<u64> {
        self.correction
    }

    pub fn entry(&self) -> Option<DatasetEntry> {
        if self.scenes == 0 || self.scene >= self.scenes || self.title.is_empty() {
            return None;
        }
        Some(
            DatasetEntry::restored(
                Path::new(&self.path).to_path_buf(),
                self.group.clone(),
                self.scene,
                self.scenes,
                self.scene_name.clone(),
                self.well,
                self.plate.clone(),
            )
            .at_stitched(
                self.stitched
                    .as_ref()
                    .map(|path| Path::new(path).to_path_buf()),
            ),
        )
    }
}

pub(super) fn corrections(plan: &Plan) -> Vec<Result<Option<Protocol>, Fault>> {
    plan.datasets
        .iter()
        .map(|dataset| correction_at(&plan.output.join(dataset.folder())))
        .collect()
}

fn correction_at(folder: &Path) -> Result<Option<Protocol>, Fault> {
    let path = folder.join(CORRECTION);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Fault::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    Protocol::from_toml(&text)
        .map(Some)
        .map_err(|error| Fault::InvalidCorrection {
            path: path.display().to_string(),
            detail: error.to_string(),
        })
}

pub(super) fn carry_correction(folder: &Path, staging: &Path) -> Result<(), Fault> {
    let path = folder.join(CORRECTION);
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(Fault::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    let target = staging.join(CORRECTION);
    grana_file::write(&target, &text).map_err(|error| Fault::Write {
        path: target.display().to_string(),
        detail: error.to_string(),
    })
}

pub fn record(run: &Path, dataset: &Path, scene: usize, protocol: &Protocol) -> Result<(), Fault> {
    let mut record = read(run)?.ok_or_else(|| Fault::NoRunRecord {
        path: run.display().to_string(),
    })?;
    let key = dataset.display().to_string();
    let entry = record
        .datasets
        .iter_mut()
        .find(|entry| entry.path == key && entry.scene == scene)
        .ok_or_else(|| Fault::RunRecordDataset {
            key: key.clone(),
            scene,
        })?;
    let folder = run.join(&entry.folder);
    std::fs::create_dir_all(&folder).map_err(|error| Fault::Create {
        path: folder.display().to_string(),
        detail: error.to_string(),
    })?;
    let text = protocol.to_toml().map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    let path = folder.join(CORRECTION);
    grana_file::write(&path, text.as_bytes()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    entry.correction = Some(protocol.digest());
    write_run(run, &record)
}

pub fn clear(run: &Path, dataset: &Path, scene: usize) -> Result<(), Fault> {
    let mut record = read(run)?.ok_or_else(|| Fault::NoRunRecord {
        path: run.display().to_string(),
    })?;
    let key = dataset.display().to_string();
    let entry = record
        .datasets
        .iter_mut()
        .find(|entry| entry.path == key && entry.scene == scene)
        .ok_or_else(|| Fault::RunRecordDataset {
            key: key.clone(),
            scene,
        })?;
    let folder = run.join(&entry.folder);
    let path = folder.join(CORRECTION);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Fault::Remove {
                path: path.display().to_string(),
                detail: error.to_string(),
            });
        }
    }
    entry.correction = None;
    write_run(run, &record)
}

pub(super) fn write(
    plan: &Plan,
    evidence: &[resume::Evidence],
    rows: &[Option<Row>],
    corrections: &[Option<Protocol>],
    overrides: &[Option<Protocol>],
    artifacts: &[String],
    cancel: &Cancel,
) -> Result<(), Fault> {
    let artifact_digests = if artifacts.is_empty() {
        read(&plan.output)
            .ok()
            .flatten()
            .map_or_else(Vec::new, |run| run.artifact_digests)
    } else {
        artifacts
            .iter()
            .filter(|name| name.as_str() != RUN)
            .map(|name| resume::artifact_of(&plan.output, name, cancel))
            .collect::<Result<Vec<_>, Fault>>()?
    };
    let run = Run {
        format: FORMAT,
        build: resume::build(),
        protocol: plan.protocol.digest(),
        jobs: plan.jobs,
        project: plan.project,
        channels: plan.channels,
        artifacts: artifacts.to_vec(),
        artifact_digests,
        datasets: plan
            .datasets
            .iter()
            .enumerate()
            .map(|(index, dataset)| {
                let row = rows.get(index).and_then(Option::as_ref);
                let held = evidence.get(index).copied().unwrap_or_else(resume::empty);
                RunDataset {
                    path: dataset.path().display().to_string(),
                    stitched: dataset.stitched().map(|path| path.display().to_string()),
                    group: dataset.group().to_string(),
                    title: dataset.title(),
                    scene: dataset.scene(),
                    scenes: dataset.scenes(),
                    scene_name: dataset.scene_name(),
                    well: dataset.well_key(),
                    plate: dataset.plate_label().map(str::to_string),
                    folder: dataset.folder().display().to_string(),
                    status: row.map_or("queued", |row| row.status.name()).to_string(),
                    objects: row.map_or(0, |row| row.objects),
                    detail: row.map_or_else(String::new, |row| row.detail.clone()),
                    content: held.content,
                    bytes: held.bytes,
                    modified: held.modified,
                    protocol: corrections
                        .get(index)
                        .and_then(Option::as_ref)
                        .or_else(|| overrides.get(index).and_then(Option::as_ref))
                        .unwrap_or(&plan.protocol)
                        .digest(),
                    correction: corrections
                        .get(index)
                        .and_then(Option::as_ref)
                        .map(Protocol::digest),
                    voxel: row.and_then(|row| row.voxel),
                    calibration: row.and_then(|row| row.calibration.clone()),
                    quality: row.map_or_else(Vec::new, |row| row.quality.clone()),
                }
            })
            .collect(),
    };
    write_run(&plan.output, &run)
}

fn write_run(output: &Path, run: &Run) -> Result<(), Fault> {
    let text = toml::to_string_pretty(run).map_err(|error| Fault::Serialize {
        detail: error.to_string(),
    })?;
    let path = output.join(RUN);
    grana_file::write(&path, text.as_bytes()).map_err(|error| Fault::Write {
        path: path.display().to_string(),
        detail: error.to_string(),
    })
}

pub fn read(output: &Path) -> Result<Option<Run>, Fault> {
    let path = output.join(RUN);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Fault::Read {
                path: path.display().to_string(),
                detail: error.to_string(),
            });
        }
    };
    let run = toml::from_str::<Run>(&text).map_err(|error| Fault::InvalidRunRecord {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if run.format != FORMAT {
        return Err(Fault::RunRecordVersion {
            path: path.display().to_string(),
        });
    }
    Ok(Some(run))
}

pub(super) fn verified(output: &Path, run: &Run, cancel: &Cancel) -> bool {
    !run.artifact_digests.is_empty()
        && run
            .artifacts
            .iter()
            .filter(|name| name.as_str() != RUN)
            .all(|name| run.artifact_digests.iter().any(|entry| &entry.name == name))
        && run
            .artifact_digests
            .iter()
            .all(|entry| resume::verified(output, entry, cancel))
}
