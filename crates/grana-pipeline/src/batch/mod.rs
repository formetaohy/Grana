mod channel;
mod discover;
mod gate;
mod hash;
mod manifest;
mod pipeline;
mod profile;
mod resume;
mod ro_crate;
mod sheet;
mod sholl;
mod stitch;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use grana_exec::{Cancel, Pipe, Poll, Sender};
use grana_i18n::stage::Stage;
use grana_protocol::Protocol;
use thiserror::Error;

use crate::capture::Capture;
use discover::dataset_workers;
use gate::Gate;
use pipeline::{analyse, artifacts};
use resume::{Evidence, build, completed, evidence};

pub use discover::{DatasetEntry, dataset_name, default_jobs, discover};
pub use grana_report::{
    Comparison, ComparisonReport, ComparisonSample, Interaction, Metric, Quality, Significance,
    interaction_table, significance_table,
};
pub use manifest::{
    Run, RunDataset, clear as clear_correction, read as read_run, record as record_correction,
};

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

const RESULT: &str = "result.toml";

const COMPARISON: &str = "comparison.svg";

const REPORT: &str = "report.pdf";

const PAGES: &str = "pages.toml";

const TREND: &str = "comparison_trend.csv";

const CAPACITY: usize = 64;

pub const MAX_JOBS: usize = 16;

const ANALYSIS_REVISION: u32 = 20;

pub struct Plan {
    pub protocol: Protocol,
    pub datasets: Vec<DatasetEntry>,
    pub output: PathBuf,
    pub jobs: usize,
    pub project: bool,
    pub channels: bool,
    pub capture: Option<Arc<dyn Capture>>,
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
    Dataset {
        index: usize,
        outcome: Outcome,
    },
    Comparison(ComparisonReport),
    Failed(String),
    Done {
        cancelled: bool,
    },
}

pub enum Outcome {
    Complete {
        objects: usize,
        detail: String,
        resumed: bool,
    },
    Failed {
        detail: String,
    },
}

pub enum BatchPoll {
    Event(Event),
    Empty,
    Closed,
}

#[derive(Debug, Error)]
pub enum DiscoverError {
    #[error("failed to read {path}: {detail}")]
    Read { path: String, detail: String },
}

pub struct Batch {
    events: Pipe<Event>,
    cancel: Cancel,
    gate: Arc<Gate>,
}

#[derive(Clone)]
pub struct Control {
    cancel: Cancel,
    gate: Arc<Gate>,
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
        std::thread::Builder::new()
            .name("grana-batch".to_string())
            .spawn(move || execute(plan, events, token, pause))
            .expect("the batch coordinator starts");
        Self {
            events: pipe,
            cancel,
            gate,
        }
    }

    pub fn control(&self) -> Control {
        Control {
            cancel: self.cancel.clone(),
            gate: Arc::clone(&self.gate),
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
        Event::Dataset { index, outcome } => match outcome {
            Outcome::Complete {
                objects,
                detail,
                resumed,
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

struct Task<'a> {
    protocol: &'a Protocol,
    workers: usize,
    digest: u64,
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

struct Progress<'a> {
    index: usize,
    events: &'a Sender<Event>,
    cancel: &'a Cancel,
    gate: &'a Gate,
}

impl Progress<'_> {
    fn hold(&self) -> bool {
        self.gate.hold(self.cancel)
    }
}

fn execute(plan: Plan, events: Sender<Event>, cancel: Cancel, gate: Arc<Gate>) {
    let mut plan = plan;
    let corrections = match manifest::corrections(&plan) {
        Ok(corrections) => corrections,
        Err(detail) => {
            let _ = events.send(Event::Failed(detail));
            let _ = events.send(Event::Done { cancelled: false });
            return;
        }
    };
    if let Err(detail) = prepare(&plan, &corrections) {
        let _ = events.send(Event::Failed(detail));
        let _ = events.send(Event::Done { cancelled: false });
        return;
    }
    if let Err(detail) = restitch(&mut plan, &events, &cancel, &gate) {
        let _ = events.send(Event::Failed(detail));
        let _ = events.send(Event::Done { cancelled: false });
        return;
    }
    if cancel.cancelled() {
        let _ = events.send(Event::Done { cancelled: true });
        return;
    }
    let evidence = match evidence_of(&plan, &cancel) {
        Ok(Some(evidence)) => evidence,
        Ok(None) => {
            let _ = events.send(Event::Done { cancelled: true });
            return;
        }
        Err(detail) => {
            let _ = events.send(Event::Failed(detail));
            let _ = events.send(Event::Done { cancelled: false });
            return;
        }
    };
    if let Err(detail) = manifest::write(&plan, &evidence, &[], &corrections) {
        let _ = events.send(Event::Failed(detail));
        let _ = events.send(Event::Done { cancelled: false });
        return;
    }
    let next = AtomicUsize::new(0);
    let rows = Mutex::new((0..plan.datasets.len()).map(|_| None).collect::<Vec<_>>());
    let jobs = plan.jobs.clamp(1, MAX_JOBS).min(plan.datasets.len().max(1));
    let workers = dataset_workers(jobs);
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let events = events.clone();
            let cancel = cancel.clone();
            let gate = Arc::clone(&gate);
            let next = &next;
            let rows = &rows;
            let plan = &plan;
            let evidence = &evidence;
            let corrections = &corrections;
            scope.spawn(move || {
                while gate.hold(&cancel) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= plan.datasets.len() {
                        break;
                    }
                    let protocol = corrections[index].as_ref().unwrap_or(&plan.protocol);
                    let task = Task {
                        protocol,
                        workers,
                        digest: protocol.digest(),
                        evidence: evidence[index],
                        index,
                        project: plan.project,
                        channels: plan.channels,
                        corrected: corrections[index].is_some(),
                        capture: plan.capture.as_deref(),
                        events: &events,
                        cancel: &cancel,
                        gate: &gate,
                    };
                    if let Err(fault) = grana_exec::contain(|| work(plan, &task, rows)) {
                        let detail = fault.describe(&plan.datasets[index].title());
                        store(
                            rows,
                            index,
                            Row {
                                status: Status::Failed,
                                objects: 0,
                                detail: detail.clone(),
                                quality: Vec::new(),
                                voxel: None,
                                calibration: None,
                            },
                        );
                        let _ = events.send(Event::Failed(detail));
                    }
                }
            });
        }
    });
    if cancel.cancelled() {
        let mut rows = lock(&rows);
        for row in rows.iter_mut() {
            if row.is_none() {
                *row = Some(Row {
                    status: Status::Cancelled,
                    objects: 0,
                    detail: "the run was cancelled".to_string(),
                    quality: Vec::new(),
                    voxel: None,
                    calibration: None,
                });
            }
        }
    }
    let mut summary = vec![grana_measure::csv::line(&[
        "dataset", "group", "well", "row", "column", "field", "status", "objects", "detail",
    ])];
    let rows = lock(&rows);
    for (index, row) in rows.iter().enumerate() {
        if let Some(row) = row {
            let dataset = &plan.datasets[index];
            summary.push(row_line(dataset, row));
        }
    }
    if let Err(error) = grana_file::write(
        &plan.output.join("summary.csv"),
        summary.concat().as_bytes(),
    ) {
        let _ = events.send(Event::Failed(format!(
            "failed to write the batch summary: {error}"
        )));
    }
    if let Err(error) = grana_file::write(
        &plan.output.join("quality.csv"),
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
        )
        .as_bytes(),
    ) {
        let _ = events.send(Event::Failed(format!(
            "failed to write the batch quality report: {error}"
        )));
    }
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
            grana_i18n::batch::units_apart(
                pipeline::language(),
                &conflict.first,
                &conflict.second,
                &units,
            )
        );
    }
    let comparison = {
        let (report, csv) = grana_report::comparison(compared.into_iter().flat_map(|row| {
            row.as_ref()
                .map_or(&[][..], |row| row.quality.as_slice())
                .iter()
        }));
        if let Err(error) = grana_file::write(&plan.output.join("comparison.csv"), csv.as_bytes()) {
            let _ = events.send(Event::Failed(format!(
                "failed to write the batch comparison: {error}"
            )));
        }
        if let Err(error) = grana_file::write(
            &plan.output.join("comparison_significance.csv"),
            grana_report::significance_table(&report.tests).as_bytes(),
        ) {
            let _ = events.send(Event::Failed(format!(
                "failed to write the batch significance: {error}"
            )));
        }
        if let Err(error) = grana_file::write(
            &plan.output.join(TREND),
            grana_report::interaction_table(&report.interactions).as_bytes(),
        ) {
            let _ = events.send(Event::Failed(format!(
                "failed to write the batch time interaction: {error}"
            )));
        }
        if let Err(error) = grana_file::write(
            &plan.output.join("comparison_frames.csv"),
            grana_report::comparison_frames(&report.metrics, &report.groups).as_bytes(),
        ) {
            let _ = events.send(Event::Failed(format!(
                "failed to write the batch comparison frames: {error}"
            )));
        }
        if let Err(error) = grana_file::write(
            &plan.output.join("samples.csv"),
            grana_report::samples(&report.metrics, &report.groups).as_bytes(),
        ) {
            let _ = events.send(Event::Failed(format!(
                "failed to write the batch comparison samples: {error}"
            )));
        }
        let pages = grana_report::pages(
            &report,
            grana_chart::DistributionStyle::Box,
            pipeline::language(),
        );
        let mut recorded = Vec::new();
        for dataset in &plan.datasets {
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
        if (!pages.is_empty() || !recorded.is_empty())
            && let Err(detail) =
                grana_page::write_report(&pages, &recorded, &plan.output.join(REPORT))
        {
            let _ = events.send(Event::Failed(detail));
        }
        if !pages.is_empty() {
            let sheet = grana_chart::Page::Sheet(Box::new(grana_chart::Sheet::new(pages, 2)));
            if let Err(detail) = grana_page::write_page(&sheet, &plan.output.join(COMPARISON)) {
                let _ = events.send(Event::Failed(detail));
            }
        }
        if let Err(detail) = manifest::write(&plan, &evidence, &rows, &corrections) {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) = sheet::write(&plan, &rows, &report) {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) = sheet::significance(&plan, &report) {
            let _ = events.send(Event::Failed(detail));
        }
        if let Err(detail) = ro_crate::write(&plan, &rows, &evidence) {
            let _ = events.send(Event::Failed(detail));
        }
        report
    };
    let _ = events.send(Event::Comparison(comparison));
    drop(rows);
    let _ = events.send(Event::Done {
        cancelled: cancel.cancelled(),
    });
}

fn restitch(
    plan: &mut Plan,
    events: &Sender<Event>,
    cancel: &Cancel,
    gate: &Gate,
) -> Result<(), String> {
    let Some(spec) = plan.protocol.stitch().cloned() else {
        return Ok(());
    };
    let output = plan.output.clone();
    for (index, dataset) in plan.datasets.iter_mut().enumerate() {
        if !gate.hold(cancel) {
            return Ok(());
        }
        let progress = Progress {
            index,
            events,
            cancel,
            gate,
        };
        stitch::place(&output, dataset, &spec, &progress, cancel)?;
    }
    Ok(())
}

fn prepare(plan: &Plan, corrections: &[Option<Protocol>]) -> Result<(), String> {
    let captures = plan.protocol.snapshot().is_some()
        || corrections
            .iter()
            .flatten()
            .any(|protocol| protocol.snapshot().is_some());
    if captures {
        let capture = plan.capture.as_ref().ok_or_else(|| {
            "the protocol requests captures but this run carries no renderer".to_string()
        })?;
        capture.open()?;
    }
    std::fs::create_dir_all(&plan.output)
        .map_err(|error| format!("failed to create {}: {error}", plan.output.display()))?;
    plan.protocol
        .write(&plan.output.join(grana_protocol::Protocol::FILE))
        .map_err(|error| error.to_string())?;
    let mut folders = Vec::new();
    for dataset in &plan.datasets {
        let folder = dataset.folder();
        if folders.contains(&folder) {
            return Err(format!(
                "two datasets share the output folder {}",
                folder.display()
            ));
        }
        folders.push(folder);
    }
    Ok(())
}

fn work(plan: &Plan, task: &Task<'_>, rows: &Mutex<Vec<Option<Row>>>) {
    let index = task.index;
    let dataset = &plan.datasets[index];
    let folder = plan.output.join(dataset.folder());
    let artifacts = artifacts(task.protocol, &dataset.title(), task.project, task.channels);
    if let Some(record) = completed(
        &folder,
        task.digest,
        &build(),
        task.evidence.content,
        &artifacts,
        task.evidence.modified,
    ) {
        let detail = marked(record.detail.clone(), task.corrected);
        let _ = task.events.send(Event::Dataset {
            index,
            outcome: Outcome::Complete {
                objects: record.objects,
                detail: detail.clone(),
                resumed: true,
            },
        });
        store(
            rows,
            index,
            Row {
                status: Status::Resumed,
                objects: record.objects,
                detail,
                quality: record.quality,
                voxel: Some(record.voxel),
                calibration: Some(record.calibration),
            },
        );
        return;
    }
    let _ = task.events.send(Event::Started {
        index,
        name: dataset.label(),
    });
    match analyse(task, dataset, &plan.output) {
        Ok(report) => {
            let detail = marked(report.detail, task.corrected);
            let _ = task.events.send(Event::Dataset {
                index,
                outcome: Outcome::Complete {
                    objects: report.objects,
                    detail: detail.clone(),
                    resumed: false,
                },
            });
            store(
                rows,
                index,
                Row {
                    status: Status::Ok,
                    objects: report.objects,
                    detail,
                    quality: report.quality,
                    voxel: Some(report.voxel),
                    calibration: Some(
                        grana_archive::calibration_name(report.calibration).to_string(),
                    ),
                },
            );
        }
        Err(detail) => {
            if task.cancel.cancelled() {
                store(
                    rows,
                    index,
                    Row {
                        status: Status::Cancelled,
                        objects: 0,
                        detail: "the run was cancelled".to_string(),
                        quality: Vec::new(),
                        voxel: None,
                        calibration: None,
                    },
                );
                return;
            }
            let _ = task.events.send(Event::Dataset {
                index,
                outcome: Outcome::Failed {
                    detail: detail.clone(),
                },
            });
            store(
                rows,
                index,
                Row {
                    status: Status::Failed,
                    objects: 0,
                    detail,
                    quality: Vec::new(),
                    voxel: None,
                    calibration: None,
                },
            );
        }
    }
}

fn row_line(dataset: &DatasetEntry, row: &Row) -> String {
    let index = |value: Option<usize>| value.map_or_else(String::new, |value| value.to_string());
    grana_measure::csv::line(&[
        &dataset.title(),
        dataset.group(),
        dataset.plate_label().unwrap_or_default(),
        &index(dataset.well_row()),
        &index(dataset.well_column()),
        &index(dataset.well_field()),
        row.status.name(),
        &row.objects.to_string(),
        &row.detail,
    ])
}

fn evidence_of(plan: &Plan, cancel: &Cancel) -> Result<Option<Vec<Evidence>>, String> {
    let collected = Mutex::new((0..plan.datasets.len()).map(|_| None).collect::<Vec<_>>());
    let failure: Mutex<Option<String>> = Mutex::new(None);
    let next = AtomicUsize::new(0);
    let threads = plan.jobs.clamp(1, MAX_JOBS).min(plan.datasets.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let collected = &collected;
            let failure = &failure;
            let next = &next;
            scope.spawn(move || {
                loop {
                    if cancel.cancelled()
                        || failure
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .is_some()
                    {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= plan.datasets.len() {
                        return;
                    }
                    match evidence(plan.datasets[index].image_path(), cancel) {
                        Ok(Some(found)) => {
                            collected.lock().unwrap_or_else(|error| error.into_inner())[index] =
                                Some(found);
                        }
                        Ok(None) => return,
                        Err(detail) => {
                            let mut failure =
                                failure.lock().unwrap_or_else(|error| error.into_inner());
                            if failure.is_none() {
                                *failure = Some(detail);
                            }
                            return;
                        }
                    }
                }
            });
        }
    });
    if let Some(detail) = failure
        .into_inner()
        .unwrap_or_else(|error| error.into_inner())
    {
        return Err(detail);
    }
    if cancel.cancelled() {
        return Ok(None);
    }
    Ok(collected
        .into_inner()
        .unwrap_or_else(|error| error.into_inner())
        .into_iter()
        .collect())
}

fn lock(rows: &Mutex<Vec<Option<Row>>>) -> MutexGuard<'_, Vec<Option<Row>>> {
    rows.lock().unwrap_or_else(|error| error.into_inner())
}

fn store(rows: &Mutex<Vec<Option<Row>>>, index: usize, row: Row) {
    lock(rows)[index] = Some(row);
}

fn marked(mut detail: String, corrected: bool) -> String {
    if corrected {
        detail.push_str(" (corrected)");
    }
    detail
}
