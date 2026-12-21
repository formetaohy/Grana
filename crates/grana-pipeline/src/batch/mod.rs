mod artifact;
mod channel;
mod discover;
mod distance;
mod figure;
mod gate;
mod html;
mod manifest;
mod overrides;
mod pipeline;
mod plate;
mod profile;
mod resume;
mod ro_crate;
mod sheet;
mod sholl;
mod stage;
mod step;
mod stitch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::stage::Stage;
use grana_exec::{Cancel, Pipe, Poll, Sender};
use grana_fault::Fault;
use grana_protocol::{Protocol, ProtocolDigest};
use grana_sync::Mutex;

use crate::capture::Capture;
use discover::dataset_workers;
use gate::Gate;
use pipeline::analyse;
use resume::{Evidence, build, completed, digested, written_labels};

pub use discover::{DatasetEntry, WellKey, dataset_name, default_jobs, discover};
pub use grana_report::{
    Comparison, ComparisonReport, ComparisonSample, Interaction, Metric, Quality, Significance,
    interaction_table, significance_table,
};
pub use manifest::{
    Run, RunDataset, clear as clear_correction, read as read_run, record as record_correction,
};
pub use plate::{PlateMeta, PlateReportOptions};
pub use resume::{Artifact as ResultArtifact, DatasetResult, LabelArtifact as ResultLabel};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Resumed,
    Failed,
    Cancelled,
}

impl Status {
    pub fn of(name: &str) -> Option<Self> {
        match name {
            "ok" => Some(Self::Ok),
            "resumed" => Some(Self::Resumed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Resumed => "resumed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn captured(self) -> bool {
        matches!(self, Self::Ok | Self::Resumed)
    }
}

pub(super) struct Row {
    pub(super) status: Status,
    pub(super) objects: usize,
    pub(super) detail: String,
    pub(super) quality: Vec<Quality>,
    pub(super) voxel: Option<[f32; 3]>,
    pub(super) calibration: Option<String>,
}

pub(super) struct Digests {
    pub(super) plan: ProtocolDigest,
    pub(super) effective: Vec<ProtocolDigest>,
    pub(super) correction: Vec<Option<ProtocolDigest>>,
}

impl Digests {
    fn of(
        plan: &Plan,
        corrections: &[Option<Protocol>],
        overrides: &[Option<Arc<Protocol>>],
    ) -> Self {
        let plan_digest = plan.protocol.digest();
        let correction = corrections
            .iter()
            .map(|protocol| protocol.as_ref().map(Protocol::digest))
            .collect::<Vec<_>>();
        let mut memoized: Vec<(usize, ProtocolDigest)> = Vec::new();
        let effective = (0..plan.datasets.len())
            .map(|index| {
                if let Some(digest) = correction[index] {
                    return digest;
                }
                if let Some(protocol) = &overrides[index] {
                    let key = Arc::as_ptr(protocol) as usize;
                    if let Some((_, digest)) = memoized.iter().find(|(held, _)| *held == key) {
                        return *digest;
                    }
                    let digest = protocol.digest();
                    memoized.push((key, digest));
                    return digest;
                }
                plan_digest
            })
            .collect();
        Self {
            plan: plan_digest,
            effective,
            correction,
        }
    }
}

const RESULT: &str = "result.toml";

const PAGES: &str = "pages.toml";

const REPORT_THUMB: &str = "report-thumb.png";

const REPORT_THUMB_SIZE: [u32; 2] = [256, 256];

pub(super) fn thumbnail_path(folder: &Path) -> PathBuf {
    folder.join(REPORT_THUMB)
}

const CAPACITY: usize = 64;

pub const MAX_JOBS: usize = 16;

const MIN_TASK_BYTES: u64 = 64 << 20;

const ANALYSIS_REVISION: u32 = 1;

pub struct Plan {
    pub protocol: Protocol,
    pub datasets: Vec<DatasetEntry>,
    pub output: PathBuf,
    pub jobs: usize,
    pub memory: Option<u64>,
    pub project: bool,
    pub channels: bool,
    pub resume: bool,
    pub plate_report: PlateReportOptions,
    pub capture: Option<Arc<dyn Capture>>,
    pub clock: grana_interop::Clock,
}

impl Plan {
    pub fn fingerprint(&self, cancel: &Cancel) -> Result<String, Fault> {
        let mut fingerprint = grana_plan::Fingerprint::new("analyze")
            .field("protocol", self.protocol.digest().to_string())
            .field("project", self.project.to_string())
            .field("channels", self.channels.to_string())
            .field("plate_layout", self.plate_report.layout.name())
            .field("plate_wells", self.plate_report.wells.join(","))
            .field(
                "plate_field",
                self.plate_report
                    .field
                    .map_or_else(String::new, |field| field.to_string()),
            )
            .field("plate_total", self.plate_report.total_fields.to_string());
        for dataset in &self.datasets {
            let excluded =
                written_labels(&self.output.join(dataset.folder()), dataset.image_path());
            let Some(evidence) = digested(dataset.image_path(), &excluded, cancel)? else {
                return Err(Fault::Cancelled);
            };
            fingerprint = fingerprint
                .field("dataset", dataset.label())
                .field("path", dataset.path().to_string_lossy().as_bytes())
                .field("group", dataset.group())
                .field("image_group", dataset.image_group().unwrap_or_default())
                .field("selection", dataset.selection().paths().join("\n"))
                .field("scene", dataset.scene().to_string())
                .field("scenes", dataset.scenes().to_string())
                .field("content", evidence.content.hex())
                .field("bytes", evidence.bytes.to_string());
        }
        Ok(fingerprint.finish())
    }
}

pub enum Event {
    Started {
        index: usize,
        name: String,
    },
    Step {
        index: usize,
        label: Stage,
    },
    Progress {
        index: usize,
        done: usize,
        total: usize,
    },
    Resumed {
        index: usize,
        stages: usize,
        steps: usize,
    },
    Dataset {
        index: usize,
        outcome: Outcome,
    },
    Comparison(ComparisonReport),
    Failed(Fault),
    Done {
        cancelled: bool,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DecodeStats {
    pub decoded_bytes: u64,
    pub requested_bytes: u64,
    pub blocks: u64,
    pub amplification: f32,
}

pub enum Outcome {
    Complete {
        objects: usize,
        detail: String,
        resumed: bool,
        decode: Option<DecodeStats>,
    },
    Failed {
        detail: Fault,
    },
}

pub enum BatchPoll {
    Event(Event),
    Empty,
    Closed,
}

struct Live {
    adopted: Option<Protocol>,
    corrections: Vec<Option<Protocol>>,
    resolved: Vec<Option<ProtocolDigest>>,
}

fn reset_live(live: &mut Live) {
    live.adopted = None;
    live.corrections.fill(None);
    live.resolved.fill(None);
}

pub struct Batch {
    events: Pipe<Event>,
    cancel: Cancel,
    gate: Arc<Gate>,
    live: Arc<Mutex<Live>>,
}

#[derive(Clone)]
pub struct Control {
    cancel: Cancel,
    gate: Arc<Gate>,
    live: Arc<Mutex<Live>>,
}

impl Control {
    pub fn pause(&self) {
        self.gate.pause();
    }

    pub fn resume(&self) {
        self.gate.resume();
    }

    pub fn paused(&self) -> bool {
        self.gate.paused()
    }

    pub fn cancel(&self) {
        self.cancel.trigger();
        self.gate.resume();
    }

    pub fn cancel_token(&self) -> Cancel {
        self.cancel.clone()
    }

    pub fn adopt(&self, protocol: Protocol) {
        self.live.lock_or_reset(reset_live).adopted = Some(protocol);
    }

    pub fn record_correction(&self, index: usize, protocol: Protocol) {
        let mut live = self.live.lock_or_reset(reset_live);
        if let Some(slot) = live.corrections.get_mut(index) {
            *slot = Some(protocol);
        }
    }

    pub fn clear_correction(&self, index: usize) {
        let mut live = self.live.lock_or_reset(reset_live);
        if let Some(slot) = live.corrections.get_mut(index) {
            *slot = None;
        }
        live.adopted = None;
    }
}

impl Batch {
    pub fn start(plan: Plan) -> Self {
        grana_log::info!(
            target: "grana::batch",
            output = %plan.output.display(),
            datasets = plan.datasets.len(),
            jobs = plan.jobs,
            project = plan.project,
            channels = plan.channels,
            "starting the batch"
        );
        let (events, pipe) = Pipe::new(CAPACITY);
        let cancel = Cancel::new();
        let gate = Gate::new();
        let token = cancel.clone();
        let pause = Arc::clone(&gate);
        let live = Arc::new(Mutex::new(Live {
            adopted: None,
            corrections: vec![None; plan.datasets.len()],
            resolved: vec![None; plan.datasets.len()],
        }));
        let held = Arc::clone(&live);
        std::thread::Builder::new()
            .name("grana-batch".to_string())
            .spawn(move || {
                let outcome =
                    grana_exec::contain(|| execute(plan, events.clone(), token, pause, held));
                if let Err(fault) = outcome {
                    let detail = fault.describe("the batch coordinator").to_string();
                    grana_log::alert!("{detail}");
                    let _ = events.send(Event::Failed(Fault::external(detail)));
                    let _ = events.send(Event::Done { cancelled: false });
                }
            })
            .expect("the batch coordinator starts");
        Self {
            events: pipe,
            cancel,
            gate,
            live,
        }
    }

    pub fn control(&self) -> Control {
        Control {
            cancel: self.cancel.clone(),
            gate: Arc::clone(&self.gate),
            live: Arc::clone(&self.live),
        }
    }

    pub fn poll(&self) -> BatchPoll {
        match self.events.poll() {
            Poll::Event(event) => {
                record(&event);
                BatchPoll::Event(event)
            }
            Poll::Empty => BatchPoll::Empty,
            Poll::Closed => BatchPoll::Closed,
        }
    }

    pub fn wait(&self) -> Option<Event> {
        let event = self.events.receive();
        if let Some(event) = event.as_ref() {
            record(event);
        }
        event
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.trigger();
        self.gate.resume();
    }
}

fn record(event: &Event) {
    match event {
        Event::Started { index, name } => {
            grana_log::info!(target: "grana::batch", index = *index, name = %name, "a dataset started");
        }
        Event::Step { .. } | Event::Progress { .. } => {}
        Event::Resumed {
            index,
            stages,
            steps,
        } => {
            grana_log::info!(
                target: "grana::batch",
                index = *index,
                stages = *stages,
                steps = *steps,
                "a dataset resumed its analysis stages"
            );
        }
        Event::Dataset { index, outcome } => match outcome {
            Outcome::Complete {
                objects,
                detail,
                resumed,
                ..
            } => {
                grana_log::info!(
                    target: "grana::batch",
                    index = *index,
                    objects = *objects,
                    detail = %detail,
                    resumed = *resumed,
                    "a dataset finished"
                );
            }
            Outcome::Failed { detail } => {
                grana_log::error!(target: "grana::batch", index = *index, detail = %detail, "a dataset failed");
            }
        },
        Event::Comparison(report) => {
            grana_log::info!(
                target: "grana::batch",
                groups = report.groups.len(),
                tests = report.tests.len(),
                "the comparison finished"
            );
        }
        Event::Failed(detail) => {
            grana_log::error!(target: "grana::batch", detail = %detail, "the batch failed");
        }
        Event::Done { cancelled } => {
            if *cancelled {
                grana_log::warn!(target: "grana::batch", "the batch was cancelled");
            } else {
                grana_log::info!(target: "grana::batch", "the batch finished");
            }
        }
    }
}

struct Progress<'a> {
    index: usize,
    events: &'a Sender<Event>,
}

struct Task<'a> {
    protocol: &'a Protocol,
    workers: usize,
    memory: Option<u64>,
    digest: ProtocolDigest,
    evidence: Evidence,
    index: usize,
    project: bool,
    channels: bool,
    corrected: bool,
    capture: Option<&'a dyn Capture>,
    events: &'a Sender<Event>,
    cancel: &'a Cancel,
    gate: &'a Gate,
}

fn execute(
    plan: Plan,
    events: Sender<Event>,
    cancel: Cancel,
    gate: Arc<Gate>,
    live: Arc<Mutex<Live>>,
) {
    let mut plan = plan;
    let mut faults: Vec<Option<Fault>> = plan
        .datasets
        .iter()
        .map(|dataset| dataset.scan_fault().cloned())
        .collect();
    let mut corrections = Vec::with_capacity(plan.datasets.len());
    for (index, correction) in manifest::corrections(&plan).into_iter().enumerate() {
        match correction {
            Ok(protocol) => corrections.push(protocol),
            Err(detail) => {
                faults[index].get_or_insert(detail);
                corrections.push(None);
            }
        }
    }
    let prepared = overrides::prepare(&plan.protocol);
    let mut overrides = Vec::with_capacity(plan.datasets.len());
    for (index, dataset) in plan.datasets.iter().enumerate() {
        match overrides::resolve(&plan.protocol, &prepared, dataset) {
            Ok(protocol) => overrides.push(protocol),
            Err(detail) => {
                faults[index].get_or_insert(detail);
                overrides.push(None);
            }
        }
    }
    let mut digests = Digests::of(&plan, &corrections, &overrides);
    let plan_digest = digests.plan;
    if let Err(detail) = prepare(&plan, &corrections, &overrides) {
        let _ = events.send(Event::Failed(detail));
        let _ = events.send(Event::Done { cancelled: false });
        return;
    }
    restitch(&mut plan, &mut faults, &events, &cancel, &gate);
    if cancel.cancelled() {
        let _ = events.send(Event::Done { cancelled: true });
        return;
    }
    let gathered = match evidence_of(&plan, &faults, &cancel) {
        Some(gathered) => gathered,
        None => {
            let _ = events.send(Event::Done { cancelled: true });
            return;
        }
    };
    let mut evidence = Vec::with_capacity(gathered.len());
    for (index, found) in gathered.into_iter().enumerate() {
        match found {
            Some(Ok(found)) => evidence.push(found),
            Some(Err(detail)) => {
                faults[index].get_or_insert(detail);
                evidence.push(resume::empty());
            }
            None => evidence.push(resume::empty()),
        }
    }
    if let Err(detail) = manifest::write(&plan, &evidence, &[], &digests, &[], &cancel) {
        let _ = events.send(Event::Failed(detail));
        let _ = events.send(Event::Done { cancelled: false });
        return;
    }
    let mut rows: Vec<Option<Row>> = (0..plan.datasets.len()).map(|_| None).collect();
    for (index, fault) in faults.iter().enumerate() {
        let Some(fault) = fault else {
            continue;
        };
        let dataset = &plan.datasets[index];
        let _ = events.send(Event::Started {
            index,
            name: dataset.label(),
        });
        let _ = events.send(Event::Dataset {
            index,
            outcome: Outcome::Failed {
                detail: fault.clone(),
            },
        });
        rows[index] = Some(Row {
            status: Status::Failed,
            objects: 0,
            detail: fault.to_string(),
            quality: Vec::new(),
            voxel: None,
            calibration: None,
        });
    }
    let filled: Vec<bool> = rows.iter().map(|row| row.is_some()).collect();
    let next = AtomicUsize::new(0);
    let requested_jobs = plan.jobs.clamp(1, MAX_JOBS).min(plan.datasets.len().max(1));
    let (jobs, memory) = match plan.memory {
        Some(total) => {
            let budgeted = (total / MIN_TASK_BYTES).max(1) as usize;
            let jobs = requested_jobs.min(budgeted);
            (jobs, Some((total / jobs as u64).max(1)))
        }
        None => (requested_jobs, None),
    };
    let workers = dataset_workers(jobs);
    let parts: Vec<(usize, Row)> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..jobs {
            let events = events.clone();
            let cancel = cancel.clone();
            let gate = Arc::clone(&gate);
            let next = &next;
            let filled = &filled;
            let plan = &plan;
            let evidence = &evidence;
            let corrections = &corrections;
            let overrides = &overrides;
            let live = &live;
            handles.push(scope.spawn(move || {
                let mut done: Vec<(usize, Row)> = Vec::new();
                while gate.hold(&cancel) {
                    if let Some(report) = grana_gpu::health() {
                        let fault = Fault::external(report.detail);
                        loop {
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= plan.datasets.len() {
                                break;
                            }
                            if filled[index] {
                                continue;
                            }
                            let _ = events.send(Event::Started {
                                index,
                                name: plan.datasets[index].label(),
                            });
                            let _ = events.send(Event::Dataset {
                                index,
                                outcome: Outcome::Failed {
                                    detail: fault.clone(),
                                },
                            });
                            done.push((
                                index,
                                Row {
                                    status: Status::Failed,
                                    objects: 0,
                                    detail: fault.to_string(),
                                    quality: Vec::new(),
                                    voxel: None,
                                    calibration: None,
                                },
                            ));
                        }
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= plan.datasets.len() {
                        break;
                    }
                    if filled[index] {
                        continue;
                    }
                    let (protocol, digest, corrected) = {
                        let held = live.lock_or_reset(reset_live);
                        if let Some(correction) = &held.corrections[index] {
                            (correction.clone(), correction.digest(), true)
                        } else if let Some(correction) = &corrections[index] {
                            (correction.clone(), correction.digest(), true)
                        } else if let Some(over) = &overrides[index] {
                            (over.as_ref().clone(), over.digest(), false)
                        } else if let Some(adopted) = &held.adopted {
                            (adopted.clone(), adopted.digest(), false)
                        } else {
                            (plan.protocol.clone(), plan_digest, false)
                        }
                    };
                    {
                        let mut held = live.lock_or_reset(reset_live);
                        if let Some(slot) = held.resolved.get_mut(index) {
                            *slot = Some(digest);
                        }
                    }
                    let protocol = match protocol.effective() {
                        Ok(protocol) => protocol,
                        Err(error) => {
                            let fault = Fault::external(error.to_string());
                            let _ = events.send(Event::Dataset {
                                index,
                                outcome: Outcome::Failed {
                                    detail: fault.clone(),
                                },
                            });
                            done.push((
                                index,
                                Row {
                                    status: Status::Failed,
                                    objects: 0,
                                    detail: fault.to_string(),
                                    quality: Vec::new(),
                                    voxel: None,
                                    calibration: None,
                                },
                            ));
                            continue;
                        }
                    };
                    let task = Task {
                        protocol: &protocol,
                        workers,
                        memory,
                        digest,
                        evidence: evidence[index],
                        index,
                        project: plan.project,
                        channels: plan.channels,
                        corrected,
                        capture: plan.capture.as_deref(),
                        events: &events,
                        cancel: &cancel,
                        gate: &gate,
                    };
                    let row = match grana_exec::contain(|| work(plan, &task)) {
                        Ok(row) => row,
                        Err(contained) => {
                            let fault = contained.describe(&plan.datasets[index].title());
                            let _ = events.send(Event::Dataset {
                                index,
                                outcome: Outcome::Failed {
                                    detail: fault.clone(),
                                },
                            });
                            Row {
                                status: Status::Failed,
                                objects: 0,
                                detail: fault.to_string(),
                                quality: Vec::new(),
                                voxel: None,
                                calibration: None,
                            }
                        }
                    };
                    done.push((index, row));
                }
                done
            }));
        }
        let mut parts: Vec<(usize, Row)> = Vec::new();
        for handle in handles {
            match handle.join() {
                Ok(part) => parts.extend(part),
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        parts
    });
    for (index, row) in parts {
        rows[index] = Some(row);
    }
    {
        let held = live.lock_or_reset(reset_live);
        for index in 0..plan.datasets.len() {
            let correction = held.corrections[index]
                .as_ref()
                .or(corrections[index].as_ref());
            digests.correction[index] = correction.map(Protocol::digest);
            if let Some(digest) = digests.correction[index] {
                digests.effective[index] = digest;
            } else if let Some(digest) = held.resolved[index] {
                digests.effective[index] = digest;
            }
        }
    }
    if cancel.cancelled() {
        for row in rows.iter_mut() {
            if row.is_none() {
                *row = Some(Row {
                    status: Status::Cancelled,
                    objects: 0,
                    detail: Fault::Cancelled.to_string(),
                    quality: Vec::new(),
                    voxel: None,
                    calibration: None,
                });
            }
        }
    }
    let mut summary = vec![grana_measure::csv::line(&[
        "dataset", "group", "plate", "well", "row", "column", "field", "status", "objects",
        "detail",
    ])];
    let all_resumed = !rows.is_empty()
        && rows.iter().all(|row| {
            row.as_ref()
                .is_some_and(|row| row.status == Status::Resumed)
        });
    if all_resumed
        && let Ok(Some(run)) = manifest::read(&plan.output)
        && run
            .artifacts()
            .iter()
            .any(|file| file == artifact::REPORT_HTML)
        && manifest::verified(&plan.output, &run, &cancel)
    {
        let _ = evidence;
        let _ = events.send(Event::Comparison(run.comparison()));
        let _ = events.send(Event::Done {
            cancelled: cancel.cancelled(),
        });
        return;
    }
    for (index, row) in rows.iter().enumerate() {
        if let Some(row) = row {
            let dataset = &plan.datasets[index];
            summary.push(row_line(dataset, row));
        }
    }
    let mut produced: Vec<String> = vec![
        grana_protocol::Protocol::FILE.to_string(),
        manifest::RUN.to_string(),
    ];
    csv_output(
        &plan.output,
        artifact::SUMMARY_CSV,
        summary.concat(),
        &events,
        &mut produced,
    );
    let plate_samples = plan
        .datasets
        .iter()
        .enumerate()
        .filter_map(|(index, dataset)| {
            let well = dataset.well_key()?;
            let row = rows.get(index).and_then(Option::as_ref);
            Some(grana_report::PlateSample {
                plate: dataset.group().to_string(),
                well: well.label().to_string(),
                row: well.row(),
                column: well.column(),
                field: well.field(),
                dataset: dataset.title(),
                status: row.map_or("queued", |row| row.status.name()).to_string(),
                quality: row.map_or_else(Vec::new, |row| row.quality.clone()),
            })
        })
        .collect::<Vec<_>>();
    if let Some(table) = grana_report::plate_table_of(&plate_samples) {
        csv_output(
            &plan.output,
            artifact::PLATE_CSV,
            table.csv(),
            &events,
            &mut produced,
        );
    }
    let plate_built = match plate::build(&plan, &rows, &plate_samples, &mut produced) {
        Ok(built) => built,
        Err(detail) => {
            let _ = events.send(Event::Failed(detail));
            plate::Built {
                panels: Vec::new(),
                pages: Vec::new(),
            }
        }
    };
    csv_output(
        &plan.output,
        artifact::QUALITY_CSV,
        grana_report::table(
            &plan
                .datasets
                .iter()
                .enumerate()
                .map(|(index, dataset)| grana_report::QualityDataset {
                    group: dataset.group().to_string(),
                    name: dataset.title(),
                    scene: dataset.scene_label(),
                    status: rows
                        .get(index)
                        .and_then(Option::as_ref)
                        .map_or("queued", |row| row.status.name()),
                    quality: rows
                        .get(index)
                        .and_then(Option::as_ref)
                        .map_or(&[][..], |row| row.quality.as_slice()),
                })
                .collect::<Vec<_>>(),
        ),
        &events,
        &mut produced,
    );
    let settled = |row: &&Option<Row>| {
        row.as_ref()
            .is_some_and(|row| row.status.captured() && !row.quality.is_empty())
    };
    let compared = rows.iter().filter(settled).collect::<Vec<_>>();
    let qualities = compared
        .iter()
        .flat_map(|row| {
            row.as_ref()
                .map_or(&[][..], |row| row.quality.as_slice())
                .iter()
        })
        .collect::<Vec<_>>();
    for conflict in grana_report::conflicts(&qualities) {
        let units = conflict
            .units
            .iter()
            .map(|unit| unit.suffix().to_string())
            .collect::<Vec<_>>()
            .join(" / ");
        grana_log::alert!(
            "{}",
            crate::copy::units_apart(&conflict.first, &conflict.second, &units)
        );
    }
    let comparison = {
        let (report, csv) = grana_report::comparison(compared.into_iter().flat_map(|row| {
            row.as_ref()
                .map_or(&[][..], |row| row.quality.as_slice())
                .iter()
        }));
        csv_output(
            &plan.output,
            artifact::COMPARISON_CSV,
            csv,
            &events,
            &mut produced,
        );
        csv_output(
            &plan.output,
            artifact::SIGNIFICANCE_CSV,
            grana_report::significance_table(&report.tests),
            &events,
            &mut produced,
        );
        csv_output(
            &plan.output,
            artifact::TREND_CSV,
            grana_report::interaction_table(&report.interactions),
            &events,
            &mut produced,
        );
        csv_output(
            &plan.output,
            artifact::FRAMES_CSV,
            grana_report::comparison_frames(&report.metrics, &report.groups),
            &events,
            &mut produced,
        );
        csv_output(
            &plan.output,
            artifact::SAMPLES_CSV,
            grana_report::samples(&report.metrics, &report.groups),
            &events,
            &mut produced,
        );
        let pages = grana_report::pages(&report, grana_chart::DistributionStyle::Box);
        let mut recorded = Vec::new();
        for (index, dataset) in plan.datasets.iter().enumerate() {
            let captured = rows
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|row| row.status.captured());
            if !captured {
                continue;
            }
            let path = plan.output.join(dataset.folder()).join(PAGES);
            if !path.exists() {
                continue;
            }
            match grana_page::Recorded::read(&path) {
                Ok(pages) => recorded.extend(pages),
                Err(detail) => {
                    let _ = events.send(Event::Failed(detail));
                }
            }
        }
        let figure_pages = match figure::write(&plan, &rows, &report, &mut produced) {
            Ok(pages) => pages,
            Err(detail) => {
                let _ = events.send(Event::Failed(detail));
                Vec::new()
            }
        };
        if !plate_built.pages.is_empty()
            || !pages.is_empty()
            || !figure_pages.is_empty()
            || !recorded.is_empty()
        {
            match grana_page::write_report_with_pages(
                &pages,
                &plate_built.pages,
                &figure_pages,
                &recorded,
                &plan.output.join(artifact::REPORT_PDF),
            ) {
                Ok(_) => produced.push(artifact::REPORT_PDF.to_string()),
                Err(detail) => {
                    let _ = events.send(Event::Failed(detail));
                }
            }
        }
        if !pages.is_empty() {
            let sheet = grana_chart::Page::Sheet(Box::new(grana_chart::Sheet::new(pages, 2)));
            match grana_page::write_page(&sheet, &plan.output.join(artifact::COMPARISON_SVG)) {
                Ok(_) => produced.push(artifact::COMPARISON_SVG.to_string()),
                Err(detail) => {
                    let _ = events.send(Event::Failed(detail));
                }
            }
        }
        if let Err(detail) = sheet::write(&plan, &rows, &report, &mut produced) {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) = sheet::significance(&plan, &report, &mut produced) {
            let _ = events.send(Event::Failed(detail));
        }
        let figure_html = figure_pages
            .first()
            .map(|page| grana_vector::write_svg_inline(page, "grana-figure-"));
        if let Err(detail) = html::write(
            &plan,
            &rows,
            &report,
            &digests,
            figure_html.as_deref(),
            &plate_built.panels,
            &mut produced,
        ) {
            let _ = events.send(Event::Failed(detail));
        }
        let artifacts = produced.clone();
        if let Err(detail) = manifest::write(&plan, &evidence, &rows, &digests, &artifacts, &cancel)
        {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) = artifact::sweep(&plan.output, &produced) {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) =
            ro_crate::write(&plan, &rows, &evidence, &produced, &digests, &plan.clock)
        {
            let _ = events.send(Event::Failed(detail));
        }
        report
    };
    let _ = events.send(Event::Comparison(comparison));
    let _ = events.send(Event::Done {
        cancelled: cancel.cancelled(),
    });
}

fn restitch(
    plan: &mut Plan,
    faults: &mut [Option<Fault>],
    events: &Sender<Event>,
    cancel: &Cancel,
    gate: &Gate,
) {
    let Some(spec) = plan.protocol.stitch().cloned() else {
        return;
    };
    let output = plan.output.clone();
    for (index, dataset) in plan.datasets.iter_mut().enumerate() {
        if !gate.hold(cancel) {
            return;
        }
        if faults[index].is_some() {
            continue;
        }
        let progress = Progress { index, events };
        if let Err(detail) = stitch::place(&output, dataset, &spec, &progress, cancel) {
            faults[index].get_or_insert(detail);
        }
    }
}

fn prepare(
    plan: &Plan,
    corrections: &[Option<Protocol>],
    overrides: &[Option<Arc<Protocol>>],
) -> Result<(), Fault> {
    let captures_protocol = |protocol: &Protocol| {
        protocol.snapshot().is_some()
            || protocol
                .figure()
                .is_some_and(|figure| figure.view_panels().next().is_some())
    };
    let captures = captures_protocol(&plan.protocol)
        || corrections.iter().flatten().any(&captures_protocol)
        || overrides
            .iter()
            .flatten()
            .any(|protocol| captures_protocol(protocol.as_ref()));
    let plate = plan
        .datasets
        .iter()
        .any(|dataset| dataset.well_key().is_some());
    if captures || (plate && plan.capture.is_some()) {
        let capture = plan.capture.as_ref().ok_or(Fault::NoRenderer)?;
        capture.open()?;
    }
    std::fs::create_dir_all(&plan.output).map_err(|error| Fault::Create {
        path: plan.output.display().to_string(),
        detail: error.to_string(),
    })?;
    plan.protocol
        .write(&plan.output.join(grana_protocol::Protocol::FILE))
        .map_err(|error| Fault::Write {
            path: plan
                .output
                .join(grana_protocol::Protocol::FILE)
                .display()
                .to_string(),
            detail: error.to_string(),
        })?;
    let mut folders = Vec::new();
    for dataset in &plan.datasets {
        let folder = dataset.folder();
        if folders.contains(&folder) {
            return Err(Fault::SharedFolder {
                path: folder.display().to_string(),
            });
        }
        folders.push(folder);
    }
    Ok(())
}

fn work(plan: &Plan, task: &Task<'_>) -> Row {
    let index = task.index;
    let dataset = &plan.datasets[index];
    let folder = plan.output.join(dataset.folder());
    let record = completed(&folder, task.digest, &build(), &task.evidence, task.cancel);
    if let Some(record) = record {
        if let Err(error) = stage::Stages::discard(&plan.output, dataset) {
            grana_log::warn!(target: "grana::batch", detail = %error, "a stale analysis checkpoint could not be removed");
        }
        let detail = marked(record.detail.clone(), task.corrected);
        let _ = task.events.send(Event::Dataset {
            index,
            outcome: Outcome::Complete {
                objects: record.objects,
                detail: detail.clone(),
                resumed: true,
                decode: None,
            },
        });
        return Row {
            status: Status::Resumed,
            objects: record.objects,
            detail,
            quality: record.quality,
            voxel: Some(record.voxel),
            calibration: Some(record.calibration),
        };
    }
    let _ = task.events.send(Event::Started {
        index,
        name: dataset.label(),
    });
    match analyse(task, dataset, &plan.output, plan.resume) {
        Ok(report) => {
            if report.resumed > 0 || report.steps > 0 {
                let _ = task.events.send(Event::Resumed {
                    index,
                    stages: report.resumed,
                    steps: report.steps,
                });
            }
            let resumed = report.resumed > 0 || report.steps > 0;
            let detail = marked(report.detail, task.corrected);
            let _ = task.events.send(Event::Dataset {
                index,
                outcome: Outcome::Complete {
                    objects: report.objects,
                    detail: detail.clone(),
                    resumed,
                    decode: Some(report.decode),
                },
            });
            Row {
                status: if resumed { Status::Resumed } else { Status::Ok },
                objects: report.objects,
                detail,
                quality: report.quality,
                voxel: Some(report.voxel),
                calibration: Some(grana_archive::calibration_name(report.calibration).to_string()),
            }
        }
        Err(fault) => {
            if task.cancel.cancelled() {
                return Row {
                    status: Status::Cancelled,
                    objects: 0,
                    detail: Fault::Cancelled.to_string(),
                    quality: Vec::new(),
                    voxel: None,
                    calibration: None,
                };
            }
            let _ = task.events.send(Event::Dataset {
                index,
                outcome: Outcome::Failed {
                    detail: fault.clone(),
                },
            });
            Row {
                status: Status::Failed,
                objects: 0,
                detail: fault.to_string(),
                quality: Vec::new(),
                voxel: None,
                calibration: None,
            }
        }
    }
}

fn row_line(dataset: &DatasetEntry, row: &Row) -> String {
    let index = |value: Option<usize>| value.map_or_else(String::new, |value| value.to_string());
    let plate = if dataset.well_key().is_some() {
        dataset.group()
    } else {
        ""
    };
    grana_measure::csv::line(&[
        &dataset.title(),
        dataset.group(),
        plate,
        dataset.well_label().unwrap_or_default(),
        &index(dataset.well_row()),
        &index(dataset.well_column()),
        &index(dataset.well_field()),
        row.status.name(),
        &row.objects.to_string(),
        &row.detail,
    ])
}

fn evidence_of(
    plan: &Plan,
    faults: &[Option<Fault>],
    cancel: &Cancel,
) -> Option<Vec<Option<Result<Evidence, Fault>>>> {
    let next = AtomicUsize::new(0);
    let threads = plan.jobs.clamp(1, MAX_JOBS).min(plan.datasets.len().max(1));
    let parts: Vec<(usize, Result<Evidence, Fault>)> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..threads {
            let next = &next;
            handles.push(scope.spawn(move || {
                let mut done: Vec<(usize, Result<Evidence, Fault>)> = Vec::new();
                loop {
                    if cancel.cancelled() {
                        return done;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= plan.datasets.len() {
                        return done;
                    }
                    if faults[index].is_some() {
                        continue;
                    }
                    let excluded = written_labels(
                        &plan.output.join(plan.datasets[index].folder()),
                        plan.datasets[index].image_path(),
                    );
                    match digested(plan.datasets[index].image_path(), &excluded, cancel) {
                        Ok(Some(found)) => done.push((index, Ok(found))),
                        Ok(None) => return done,
                        Err(detail) => done.push((index, Err(detail))),
                    }
                }
            }));
        }
        let mut parts: Vec<(usize, Result<Evidence, Fault>)> = Vec::new();
        for handle in handles {
            match handle.join() {
                Ok(part) => parts.extend(part),
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        parts
    });
    if cancel.cancelled() {
        return None;
    }
    let mut collected: Vec<Option<Result<Evidence, Fault>>> =
        (0..plan.datasets.len()).map(|_| None).collect();
    for (index, value) in parts {
        collected[index] = Some(value);
    }
    Some(collected)
}

fn csv_output(
    output: &Path,
    file: &'static str,
    text: String,
    events: &Sender<Event>,
    produced: &mut Vec<String>,
) {
    match grana_file::write(&output.join(file), text.as_bytes()) {
        Ok(()) => produced.push(file.to_string()),
        Err(error) => {
            let _ = events.send(Event::Failed(Fault::Write {
                path: output.join(file).display().to_string(),
                detail: error.to_string(),
            }));
        }
    }
}

fn marked(mut detail: String, corrected: bool) -> String {
    if corrected {
        detail.push_str(" (corrected)");
    }
    detail
}
