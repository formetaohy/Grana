use std::path::Path;

use serde::{Deserialize, Serialize};

use grana_base::exec::Cancel;
use grana_base::fault::Fault;
use grana_core::Fingerprint;
use grana_protocol::ProtocolDigest;
use grana_report::Quality;

use super::discover::{DatasetEntry, WellKey};
use super::resume;
use super::{Plan, Row};

pub(super) const RUN: &str = "run.toml";

const FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    format: u32,
    build: String,
    protocol: ProtocolDigest,
    jobs: usize,
    project: bool,
    channels: bool,
    #[serde(default, skip_serializing_if = "super::PlateReportOptions::is_default")]
    plate_report: super::PlateReportOptions,
    artifacts: Vec<String>,
    artifact_digests: Vec<resume::Artifact>,
    datasets: Vec<RunDataset>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunDataset {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    stitched: Option<String>,
    group: String,
    title: String,
    scene: usize,
    scenes: usize,
    scene_name: Option<String>,
    well: Option<WellKey>,
    plate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    selection: Vec<String>,
    folder: String,
    status: String,
    objects: usize,
    detail: String,
    content: Fingerprint,
    bytes: u64,
    modified: Option<u64>,
    protocol: ProtocolDigest,
    #[serde(skip_serializing_if = "Option::is_none")]
    voxel: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    calibration: Option<String>,
    quality: Vec<Quality>,
}

impl Run {
    pub fn build(&self) -> &str {
        &self.build
    }

    pub fn protocol(&self) -> ProtocolDigest {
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

    pub fn artifacts(&self) -> &[String] {
        &self.artifacts
    }

    pub fn plate_report(&self) -> &super::PlateReportOptions {
        &self.plate_report
    }
}

impl RunDataset {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn group(&self) -> &str {
        &self.group
    }

    pub fn scene(&self) -> usize {
        self.scene
    }

    pub fn scene_name(&self) -> Option<&str> {
        self.scene_name.as_deref()
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    pub fn plate(&self) -> Option<&str> {
        self.plate.as_deref()
    }

    pub fn well(&self) -> Option<&WellKey> {
        self.well.as_ref()
    }

    pub fn well_label(&self) -> Option<&str> {
        self.well.as_ref().map(WellKey::label)
    }

    pub fn protocol(&self) -> ProtocolDigest {
        self.protocol
    }

    pub fn voxel(&self) -> Option<[f32; 3]> {
        self.voxel
    }

    pub fn calibration(&self) -> Option<&str> {
        self.calibration.as_deref()
    }

    pub fn quality(&self) -> &[Quality] {
        &self.quality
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

    pub fn entry(&self) -> Option<DatasetEntry> {
        if self.scenes == 0 || self.scene >= self.scenes || self.title.is_empty() {
            return None;
        }
        let selection =
            grana_image::Selection::from_paths(self.selection.iter().map(String::as_str)).ok()?;
        Some(
            DatasetEntry::restored(
                Path::new(&self.path).to_path_buf(),
                self.group.clone(),
                self.scene,
                self.scenes,
                self.scene_name.clone(),
                self.well.clone(),
                self.plate.clone(),
            )
            .at_stitched(
                self.stitched
                    .as_ref()
                    .map(|path| Path::new(path).to_path_buf()),
            )
            .with_selection(self.image_group.clone(), selection),
        )
    }
}

pub(super) fn write(
    plan: &Plan,
    evidence: &[resume::Evidence],
    rows: &[Option<Row>],
    digests: &super::Digests,
    artifacts: &[String],
    cancel: &Cancel,
) -> Result<(), Fault> {
    let artifact_digests = if artifacts.is_empty() {
        match read(&plan.output)? {
            Some(run) => run.artifact_digests,
            None => Vec::new(),
        }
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
        protocol: digests.plan,
        jobs: plan.jobs,
        project: plan.project,
        channels: plan.channels,
        plate_report: plan.plate_report.clone(),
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
                    well: dataset.well_key().cloned(),
                    plate: dataset.plate_label().map(str::to_string),
                    image_group: dataset.image_group().map(str::to_string),
                    selection: dataset.selection().paths(),
                    folder: dataset.folder().display().to_string(),
                    status: row.map_or("queued", |row| row.status.name()).to_string(),
                    objects: row.map_or(0, |row| row.objects),
                    detail: row.map_or_else(String::new, |row| row.detail.clone()),
                    content: held.content,
                    bytes: held.bytes,
                    modified: held.modified,
                    protocol: digests.effective[index],
                    voxel: row.and_then(|row| row.voxel),
                    calibration: row.and_then(|row| row.calibration.clone()),
                    quality: row.map_or_else(Vec::new, |row| {
                        row.quality
                            .iter()
                            .map(|quality| {
                                let mut held = quality.clone();
                                held.frames.clear();
                                held
                            })
                            .collect()
                    }),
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
