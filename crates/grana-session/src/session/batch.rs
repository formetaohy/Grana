use super::*;

use grana_i18n::batch::{RowDetail, RowState};

use crate::task::Progress;

pub(super) enum Scan {
    Discovered(Vec<grana_pipeline::DatasetEntry>),
    Run { folder: PathBuf, read: Box<RunRead> },
}

pub(super) struct RunRead {
    protocol: Protocol,
    datasets: Vec<grana_pipeline::DatasetEntry>,
    rows: Vec<BatchDataset>,
    metrics: Vec<BatchMetric>,
    comparison: Vec<BatchComparison>,
    significance: Vec<BatchSignificance>,
    interactions: Vec<BatchInteraction>,
    jobs: usize,
    project: bool,
    channels: bool,
}

impl Session {
    pub(super) fn add_batch_datasets(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::choose_datasets(self.language)),
            |session, path| {
                let Some(root) = path else {
                    return;
                };
                session.scan_batch_folder(root);
            },
        );
    }

    pub(super) fn add_batch_remote(&mut self, url: String) {
        let url = url.trim().to_string();
        if !grana_image::is_remote(&url) {
            self.batch_message = Some(Notice::NotHttpUrl(url));
            return;
        }
        self.scan_batch_folder(PathBuf::from(url));
    }

    fn scan_batch_folder(&mut self, root: PathBuf) {
        let stitch = self
            .protocol
            .as_ref()
            .and_then(|protocol| protocol.stitch().cloned());
        let task = Progress::spawn(grana_exec::Role::Read, move |_, _| {
            grana_pipeline::discover(&root, stitch.as_ref()).map(Scan::Discovered)
        });
        self.tasks.batch = Some(task);
        self.batch_message = None;
    }

    fn install_batch_datasets(&mut self, found: Vec<grana_pipeline::DatasetEntry>) {
        let mut positions: HashMap<(PathBuf, String, usize), usize> = HashMap::new();
        for (index, dataset) in self.batch_datasets.iter().enumerate() {
            positions.insert(dataset.identity(), index);
        }
        let mut added = 0;
        for dataset in found {
            match positions.get(&dataset.identity()) {
                Some(position) => self.batch_datasets[*position] = dataset,
                None => {
                    positions.insert(dataset.identity(), self.batch_datasets.len());
                    self.batch_datasets.push(dataset);
                    added += 1;
                }
            }
        }
        self.batch_message = if added == 0 {
            Some(Notice::BatchFolderHoldsNoNewDataset)
        } else {
            None
        };
        self.reset_batch_rows();
    }

    pub(super) fn choose_batch_output(&mut self) {
        self.ask(
            Inquiry::folder(grana_i18n::dialog::batch_output(self.language)),
            |session, path| {
                let Some(path) = path else {
                    return;
                };
                session.batch_output = Some(path);
                session.batch_message = None;
            },
        );
    }

    pub(super) fn open_batch_run(&mut self) {
        if self.batch_running {
            return;
        }
        self.ask(
            Inquiry::folder(grana_i18n::dialog::open_batch_run(self.language)),
            |session, path| {
                let Some(folder) = path else {
                    return;
                };
                session.read_batch_run(folder);
            },
        );
    }

    fn read_batch_run(&mut self, folder: PathBuf) {
        let task = Progress::spawn(grana_exec::Role::Read, move |_, _| read_run(folder));
        self.tasks.batch = Some(task);
    }

    fn install_batch_run(&mut self, folder: PathBuf, read: RunRead) {
        self.batch_output = Some(folder);
        self.batch_datasets = read.datasets;
        self.batch_rows = read.rows;
        self.batch_metrics = read.metrics;
        self.batch_comparison = read.comparison;
        self.batch_significance = read.significance;
        self.batch_interactions = read.interactions;
        self.batch_jobs = read.jobs;
        self.batch_project = read.project;
        self.batch_channels = read.channels;
        let snapshot = read.protocol.snapshot();
        self.batch_movies = snapshot.as_ref().is_some_and(SnapshotSpec::movies);
        self.batch_sequences = snapshot.as_ref().is_some_and(SnapshotSpec::sequences);
        self.batch_review = None;
        self.batch_review_pending = None;
        self.batch_sweep.clear();
        self.protocol_text = Some(read.protocol.summary());
        self.captured = Some(replay::CapturedProtocol {
            revision: self.revision,
            protocol: read.protocol.clone(),
        });
        self.protocol = Some(read.protocol);
        self.batch_message = None;
    }

    pub(super) fn poll_batch_scan(&mut self) -> bool {
        let Some(slot) = self.tasks.batch.as_mut() else {
            return false;
        };
        match crate::task::folded(slot.poll(), "the batch scan") {
            Poll::Event(Ok(Scan::Discovered(found))) => {
                self.tasks.batch = None;
                self.install_batch_datasets(found);
                true
            }
            Poll::Event(Ok(Scan::Run { folder, read })) => {
                self.tasks.batch = None;
                self.install_batch_run(folder, *read);
                true
            }
            Poll::Event(Err(fault)) => {
                self.tasks.batch = None;
                self.batch_message = Some(Notice::fault(fault));
                true
            }
            Poll::Empty => false,
            Poll::Closed => {
                self.tasks.batch = None;
                self.batch_message = Some(Notice::BatchReaderStopped);
                true
            }
        }
    }

    pub(super) fn review_batch_dataset(&mut self, index: usize) {
        if self.batch_running && !self.batch_paused {
            self.batch_message = Some(Notice::BatchPauseBeforeReview);
            return;
        }
        if self.loading.is_some() {
            return;
        }
        if self.dirty() {
            self.batch_message = Some(Notice::BatchSaveBeforeReview(None));
            return;
        }
        let Some(dataset) = self.batch_datasets.get(index) else {
            return;
        };
        let path = dataset.path().to_path_buf();
        let scene = dataset.scene();
        self.batch_review = None;
        self.batch_message = None;
        let remote = path.to_str().is_some_and(grana_image::is_remote);
        let transfer = if remote {
            self.begin_remote_series(path.to_string_lossy().into_owned(), 0)
        } else {
            self.begin_load(path.clone())
        };
        match transfer {
            Transfer::Started => {
                self.batch_review_pending = Some((index, path, scene));
            }
            Transfer::Held(held) => {
                self.batch_message =
                    Some(Notice::BatchSaveBeforeReview(Some(held[0].name.clone())));
            }
            Transfer::Refused => {}
        }
    }

    pub(super) fn record_batch_correction(&mut self) {
        if self.batch_running && !self.batch_paused {
            self.batch_message = Some(Notice::BatchPauseBeforeCorrection);
            return;
        }
        let Some((index, path, scene, fingerprint)) = self.batch_review.clone() else {
            self.batch_message = Some(Notice::BatchReviewBeforeCorrection);
            return;
        };
        if self.fingerprint != Some(fingerprint) || self.document.scene.is_none() {
            self.batch_message = Some(Notice::BatchReviewedLeft);
            return;
        }
        let Some(output) = self.batch_output.clone() else {
            self.batch_message = Some(Notice::BatchChooseOutput);
            return;
        };
        let protocol = match self.protocol_of() {
            Ok(protocol) => protocol.without_batch(),
            Err(fault) => {
                self.batch_message = Some(Notice::fault(fault));
                return;
            }
        };
        match grana_pipeline::record_correction(&output, &path, scene, &protocol) {
            Ok(()) => {
                if let Some(row) = self.batch_rows.get_mut(index) {
                    row.state = RowState::Corrected;
                    row.detail = RowDetail::Recorded(Box::new(row.detail.clone()));
                }
                if self.batch_running
                    && let Some(batch) = &self.batch
                {
                    let control = batch.control();
                    control.record_correction(index, protocol.clone());
                    control.adopt(protocol);
                }
                self.batch_message = None;
            }
            Err(fault) => self.batch_message = Some(Notice::fault(fault)),
        }
    }

    pub(super) fn clear_batch_correction(&mut self) {
        if self.batch_running && !self.batch_paused {
            self.batch_message = Some(Notice::BatchPauseBeforeCorrection);
            return;
        }
        let Some((index, path, scene, _)) = self.batch_review.clone() else {
            self.batch_message = Some(Notice::BatchReviewBeforeClearing);
            return;
        };
        let Some(output) = self.batch_output.clone() else {
            self.batch_message = Some(Notice::BatchChooseOutput);
            return;
        };
        match grana_pipeline::clear_correction(&output, &path, scene) {
            Ok(()) => {
                if let Some(row) = self.batch_rows.get_mut(index) {
                    row.state = RowState::Queued;
                    row.detail = RowDetail::Cleared;
                }
                if self.batch_running
                    && let Some(batch) = &self.batch
                {
                    batch.control().clear_correction(index);
                }
                self.batch_message = None;
            }
            Err(fault) => self.batch_message = Some(Notice::fault(fault)),
        }
    }

    pub(super) fn review_ready(&self) -> bool {
        self.batch_review
            .as_ref()
            .is_some_and(|(_, _, _, fingerprint)| {
                self.document.scene.is_some() && self.fingerprint == Some(*fingerprint)
            })
    }

    pub(super) fn set_batch_jobs(&mut self, jobs: u32) {
        if self.batch_running {
            return;
        }
        self.batch_jobs = jobs.clamp(1, grana_pipeline::MAX_JOBS as u32) as usize;
    }

    pub(super) fn set_batch_movies(&mut self, movies: bool) {
        self.set_batch_films(movies, self.batch_sequences);
    }

    pub(super) fn set_batch_sequences(&mut self, sequences: bool) {
        self.set_batch_films(self.batch_movies, sequences);
    }

    fn set_batch_films(&mut self, movies: bool, sequences: bool) {
        if self.batch_running || (self.batch_movies == movies && self.batch_sequences == sequences)
        {
            return;
        }
        if let Some(protocol) = self.protocol.clone() {
            match protocol.with_snapshot_options(movies, sequences) {
                Ok(protocol) => {
                    self.batch_movies = movies;
                    self.batch_sequences = sequences;
                    self.protocol_text = Some(protocol.summary());
                    self.captured = Some(replay::CapturedProtocol {
                        revision: self.revision,
                        protocol: protocol.clone(),
                    });
                    self.protocol = Some(protocol);
                    self.batch_message = None;
                }
                Err(error) => {
                    self.batch_message = Some(Notice::fault(Fault::external(error.to_string())));
                }
            }
        } else {
            self.batch_movies = movies;
            self.batch_sequences = sequences;
        }
    }

    pub(super) fn sweep_batch_dataset(
        &mut self,
        index: usize,
        set: &str,
        parameter: &str,
        value: f64,
    ) {
        if self.batch_running {
            return;
        }
        let Some(dataset) = self.batch_datasets.get(index) else {
            return;
        };
        let identity = dataset.identity();
        let Some(protocol) = self.protocol.clone() else {
            self.batch_message = Some(Notice::BatchNeedProtocol);
            return;
        };
        match protocol.variant(set, parameter, value) {
            Ok(variant) => {
                let name = protocol.name_of(set).unwrap_or(set).to_string();
                let detail = format!("{name} · {parameter} = {value}");
                self.batch_sweep.insert(identity, (variant, detail));
                self.batch_message = None;
            }
            Err(error) => {
                self.batch_message = Some(Notice::fault(Fault::external(error.to_string())));
            }
        }
    }

    pub(super) fn clear_batch_sweep(&mut self, index: usize) {
        if self.batch_running {
            return;
        }
        let Some(dataset) = self.batch_datasets.get(index) else {
            return;
        };
        self.batch_sweep.remove(&dataset.identity());
    }

    fn baked_protocol(&self, mut protocol: Protocol) -> Result<Protocol, Notice> {
        let fault = |detail: String| Notice::fault(Fault::external(detail));
        let mut assigned = 0;
        for dataset in &self.batch_datasets {
            let Some((variant, _)) = self.batch_sweep.get(&dataset.identity()) else {
                continue;
            };
            assigned += 1;
            let entry = dataset.override_for(variant.clone());
            let hits = self
                .batch_datasets
                .iter()
                .filter(|candidate| candidate.matches_override(&entry))
                .count();
            if hits != 1 {
                return Err(fault(format!(
                    "the sweep for {} would replace {hits} datasets",
                    dataset.label()
                )));
            }
            if protocol
                .overrides()
                .iter()
                .any(|entry| dataset.matches_override(entry))
            {
                return Err(fault(format!(
                    "the sweep for {} collides with a protocol override",
                    dataset.label()
                )));
            }
            protocol = protocol
                .with_override(entry)
                .map_err(|error| fault(error.to_string()))?;
        }
        if assigned != self.batch_sweep.len() {
            return Err(fault(
                "a sweep assignment names a dataset outside the batch".to_string(),
            ));
        }
        Ok(protocol)
    }

    pub(super) fn run_batch(&mut self) {
        if self.batch_running {
            return;
        }
        let Some(protocol) = self.protocol.clone() else {
            self.batch_message = Some(Notice::BatchNeedProtocol);
            return;
        };
        if self.batch_datasets.is_empty() {
            self.batch_message = Some(Notice::BatchNeedDatasets);
            return;
        }
        let Some(output) = self.batch_output.clone() else {
            self.batch_message = Some(Notice::BatchNeedOutput);
            return;
        };
        let protocol = match self.baked_protocol(protocol) {
            Ok(protocol) => protocol,
            Err(message) => {
                self.batch_message = Some(message);
                return;
            }
        };
        self.reset_batch_rows();
        self.batch_metrics.clear();
        self.batch_comparison.clear();
        self.batch_significance.clear();
        self.batch_interactions.clear();
        self.batch_running = true;
        self.batch_paused = false;
        self.batch_message = None;
        self.batch = Some(Batch::start(BatchPlan {
            protocol,
            datasets: self.batch_datasets.clone(),
            output,
            jobs: self.batch_jobs,
            memory: None,
            project: self.batch_project,
            channels: self.batch_channels,
            resume: false,
            capture: self.capturer.as_ref().map(|factory| factory()),
            clock: self.clock.clone(),
        }));
    }

    pub(super) fn set_batch_paused(&mut self, paused: bool) {
        let Some(batch) = &self.batch else {
            return;
        };
        let control = batch.control();
        if paused {
            control.pause();
        } else {
            control.resume();
        }
        self.batch_paused = control.paused();
        self.batch_message = None;
    }

    pub(super) fn reset_batch_rows(&mut self) {
        let previous = std::mem::take(&mut self.batch_rows);
        let rows_of = self
            .batch_datasets
            .iter()
            .enumerate()
            .map(|(index, dataset)| (dataset.identity(), index))
            .collect::<HashMap<_, _>>();
        self.batch_rows = self
            .batch_datasets
            .iter()
            .map(|dataset| {
                if let Some(fault) = dataset.scan_fault() {
                    return BatchDataset {
                        name: dataset.label(),
                        state: RowState::Unreadable,
                        detail: RowDetail::Fault(fault.clone()),
                    };
                }
                match rows_of
                    .get(&dataset.identity())
                    .and_then(|position| previous.get(*position))
                {
                    Some(row) => BatchDataset {
                        name: dataset.label(),
                        state: row.state.clone(),
                        detail: row.detail.clone(),
                    },
                    None => BatchDataset {
                        name: dataset.label(),
                        state: RowState::Queued,
                        detail: RowDetail::Empty,
                    },
                }
            })
            .collect();
    }

    pub(super) fn poll_batch(&mut self) -> bool {
        let Some(batch) = self.batch.take() else {
            return false;
        };
        let mut repaint = false;
        let mut finished = false;
        let mut fatal = false;
        let deadline = Instant::now() + DRAIN;
        while Instant::now() < deadline {
            let event = match batch.poll() {
                BatchPoll::Event(event) => event,
                BatchPoll::Empty => break,
                BatchPoll::Closed => {
                    if !finished {
                        self.batch_running = false;
                        self.batch_paused = false;
                        if !fatal {
                            self.batch_message = Some(Notice::BatchWorkerStopped);
                        }
                    }
                    return repaint;
                }
            };
            repaint = true;
            match event {
                BatchEvent::Started { index, name } => {
                    if let Some(row) = self.batch_rows.get_mut(index) {
                        row.name = name;
                        row.state = RowState::Started;
                    }
                }
                BatchEvent::Step { index, label } => {
                    if let Some(row) = self.batch_rows.get_mut(index) {
                        row.state = RowState::Running(label);
                    }
                }
                BatchEvent::Progress { index, done, total } => {
                    if let Some(row) = self.batch_rows.get_mut(index) {
                        row.detail = RowDetail::Progress { done, total };
                    }
                }
                BatchEvent::Resumed { .. } => {}
                BatchEvent::Dataset { index, outcome } => {
                    if let Some(row) = self.batch_rows.get_mut(index) {
                        match outcome {
                            Outcome::Complete {
                                objects, resumed, ..
                            } => {
                                row.state = RowState::Complete { resumed };
                                row.detail = RowDetail::Objects(objects);
                            }
                            Outcome::Failed { detail } => {
                                row.state = RowState::Failed;
                                row.detail = RowDetail::Fault(detail);
                            }
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    self.batch_metrics = report.metrics;
                    self.batch_comparison = report.groups;
                    self.batch_significance = report.tests;
                    self.batch_interactions = report.interactions;
                }
                BatchEvent::Failed(fault) => {
                    fatal = true;
                    self.batch_message = Some(Notice::fault(fault));
                }
                BatchEvent::Done { cancelled } => {
                    finished = true;
                    self.batch_running = false;
                    self.batch_paused = false;
                    if !fatal {
                        self.batch_message = cancelled.then_some(Notice::BatchCancelled);
                    }
                }
            }
        }
        if !finished {
            self.batch = Some(batch);
        }
        repaint
    }
}

fn read_run(folder: PathBuf) -> Result<Scan, grana_i18n::Fault> {
    let Some(run) = grana_pipeline::read_run(&folder)? else {
        return Err(grana_i18n::Fault::NoRunRecord {
            path: folder.display().to_string(),
        });
    };
    let protocol = grana_protocol::Protocol::read(&folder.join(grana_protocol::Protocol::FILE))
        .map_err(|error| grana_i18n::Fault::RunProtocolUnreadable {
            detail: error.to_string(),
        })?;
    let mut datasets = Vec::with_capacity(run.datasets().len());
    let mut rows = Vec::with_capacity(run.datasets().len());
    for dataset in run.datasets() {
        let Some(entry) = dataset.entry() else {
            return Err(grana_i18n::Fault::RunRecordReopen {
                title: dataset.title().to_string(),
            });
        };
        let state = if dataset.correction().is_some() {
            RowState::Corrected
        } else {
            match grana_pipeline::Status::of(dataset.status()) {
                Some(grana_pipeline::Status::Ok) => RowState::Complete { resumed: false },
                Some(grana_pipeline::Status::Resumed) => RowState::Complete { resumed: true },
                Some(grana_pipeline::Status::Failed) => RowState::Failed,
                Some(grana_pipeline::Status::Cancelled) => RowState::Cancelled,
                None => {
                    return Err(grana_i18n::Fault::RunRecordStatus {
                        status: dataset.status().to_string(),
                        title: dataset.title().to_string(),
                    });
                }
            }
        };
        datasets.push(entry);
        rows.push(BatchDataset {
            name: dataset.title().to_string(),
            state,
            detail: match dataset.detail().is_empty() {
                true => RowDetail::Empty,
                false => RowDetail::Reason(dataset.detail().to_string()),
            },
        });
    }
    let report = run.comparison();
    Ok(Scan::Run {
        folder,
        read: Box::new(RunRead {
            protocol,
            datasets,
            rows,
            metrics: report.metrics,
            comparison: report.groups,
            significance: report.tests,
            interactions: report.interactions,
            jobs: run.jobs().clamp(1, grana_pipeline::MAX_JOBS),
            project: run.project(),
            channels: run.channels(),
        }),
    })
}
