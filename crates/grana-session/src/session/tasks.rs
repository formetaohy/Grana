use grana_i18n::Fault;
use grana_i18n::notice::Notice;
use grana_i18n::task::Label;
use std::path::PathBuf;
use std::sync::Arc;

use super::Session;
use super::dataset::DatasetExport;
use super::derived::PendingChannel;
use super::export::Writer;
use super::mesh::{Meshes, Outcome};
use super::montage::Montage;
use super::package::Export as Package;
use super::preview::Previews;
use super::provenance::Export as Provenance;
use super::spatial::SpatialDataExport;
use crate::document::Document;
use crate::document::Outcome as DocumentOutcome;
use crate::document::Target as DocumentTarget;
use crate::recovery::Entry as RecoveryEntry;
use crate::task::{Poll, Progress};
use grana_measure::{ColumnValues, Plot, Table};
use grana_mesh::Format as MeshFormat;
use grana_pipeline::export::Summary;
use grana_scene::{
    MaterializeRequest, MeasureKey, ObjectSetId, PlotKey, PlotRequest, Rows, RowsRequest,
    TableRequest,
};

pub(super) enum Completion {
    Measure {
        key: MeasureKey,
        table: Option<Table>,
    },
    Plot {
        key: PlotKey,
        plot: Option<Plot>,
    },
    Rows(Rows),
    Interrupted(Notice),
    Materialized {
        table: Arc<Table>,
        values: ColumnValues,
    },
    Document {
        path: PathBuf,
        hash: Option<u64>,
        target: DocumentTarget,
        outcome: DocumentOutcome,
    },
    Meshes {
        format: MeshFormat,
        outcomes: Vec<(ObjectSetId, Outcome)>,
    },
    Csv {
        name: String,
        outcome: Result<PathBuf, Fault>,
    },
    File {
        subject: String,
        outcome: Result<PathBuf, Fault>,
    },
    Geff(Result<PathBuf, Fault>),
    Localizations(Result<PathBuf, Fault>),
    Provenance(Result<PathBuf, Fault>),
    Package(Result<PathBuf, Fault>),
    Dataset {
        subject: String,
        outcome: Result<Summary, Fault>,
    },
    SpatialData {
        subject: String,
        outcome: Result<grana_pipeline::SpatialSummary, Fault>,
    },
    Montage(Result<PathBuf, Fault>),
    Superres(Result<PathBuf, Fault>),
    Autosave(Result<RecoveryEntry, Fault>),
    Channel(
        PendingChannel,
        Result<super::derived::ChannelOutcome, Fault>,
    ),
}

pub(super) struct Measure {
    key: MeasureKey,
    task: Progress<Result<Table, Fault>>,
}

impl Measure {
    fn start(request: TableRequest) -> Self {
        let key = request.key();
        let task = Progress::spawn(grana_exec::Role::Compute, move |_, _| request.build());
        Self { key, task }
    }

    pub(super) fn poll(&mut self) -> Poll<Result<Result<Table, Fault>, grana_exec::Fault>> {
        self.task.poll()
    }

    pub(super) fn key(&self) -> MeasureKey {
        self.key
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }
}

pub(super) struct PlotJob {
    key: PlotKey,
    task: Progress<Option<Plot>>,
}

impl PlotJob {
    fn start(request: PlotRequest) -> Self {
        let key = request.key();
        let task = Progress::spawn(grana_exec::Role::Compute, move |_, _| request.build());
        Self { key, task }
    }

    pub(super) fn poll(&mut self) -> Poll<Result<Option<Plot>, grana_exec::Fault>> {
        self.task.poll()
    }

    pub(super) fn key(&self) -> PlotKey {
        self.key
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }
}

pub(super) struct RowsJob {
    task: Progress<Rows>,
}

impl RowsJob {
    fn start(request: RowsRequest) -> Self {
        let task = Progress::spawn(grana_exec::Role::Compute, move |_, _| request.build());
        Self { task }
    }

    pub(super) fn poll(&mut self) -> Poll<Result<Rows, grana_exec::Fault>> {
        self.task.poll()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }
}

pub(super) struct MaterializeJob {
    task: Progress<(Arc<Table>, ColumnValues)>,
}

impl MaterializeJob {
    fn start(request: MaterializeRequest) -> Self {
        let task = Progress::spawn(grana_exec::Role::Compute, move |_, _| request.build());
        Self { task }
    }

    pub(super) fn poll(&mut self) -> Poll<Result<(Arc<Table>, ColumnValues), grana_exec::Fault>> {
        self.task.poll()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }
}

#[derive(Default)]
pub(super) struct Tasks {
    pub measure: Option<Measure>,
    pub rows: Option<RowsJob>,
    pub materialize: Option<MaterializeJob>,
    pub plot: Option<PlotJob>,
    pub document: Option<Document>,
    pub meshes: Option<Meshes>,
    pub csv: Option<(Writer, String)>,
    pub file: Option<(Writer, String)>,
    pub geff: Option<Writer>,
    pub localizations: Option<Writer>,
    pub provenance: Option<Provenance>,
    pub package: Option<Package>,
    pub dataset: Option<DatasetExport>,
    pub spatialdata: Option<SpatialDataExport>,
    pub montage: Option<Montage>,
    pub batch: Option<Progress<Result<super::batch::Scan, Fault>>>,
    pub superres: Option<Writer>,
    previews: Option<Previews>,
    autosave: Option<Progress<Result<RecoveryEntry, Fault>>>,
    channels: Vec<PendingChannel>,
    pending_csv: Option<(PathBuf, MeasureKey, String)>,
}

impl Tasks {
    pub(super) fn poll(&mut self) -> (Vec<Completion>, bool) {
        let mut completions = Vec::new();
        let mut stepped = false;
        if let Some(slot) = self.measure.as_mut() {
            stepped |= slot.stepped();
            let key = slot.key();
            match slot.poll() {
                Poll::Event(Ok(Ok(table))) => {
                    self.measure = None;
                    completions.push(Completion::Measure {
                        key,
                        table: Some(table),
                    });
                }
                Poll::Event(Ok(Err(fault))) => {
                    grana_log::error!(target: "grana::session", "{}", fault);
                    self.measure = None;
                    completions.push(Completion::Interrupted(Notice::fault(fault)));
                    completions.push(Completion::Measure { key, table: None });
                }
                Poll::Event(Err(fault)) => {
                    grana_log::error!(target: "grana::session", "{}", fault.describe("measuring"));
                    self.measure = None;
                    completions.push(Completion::Measure { key, table: None });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.measure = None;
                    completions.push(Completion::Measure { key, table: None });
                }
            }
        }
        if let Some(slot) = self.plot.as_mut() {
            stepped |= slot.stepped();
            let key = slot.key();
            match slot.poll() {
                Poll::Event(Ok(plot)) => {
                    self.plot = None;
                    completions.push(Completion::Plot { key, plot });
                }
                Poll::Event(Err(fault)) => {
                    grana_log::error!(target: "grana::session", "{}", fault.describe("plotting"));
                    self.plot = None;
                    completions.push(Completion::Plot { key, plot: None });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.plot = None;
                    completions.push(Completion::Plot { key, plot: None });
                }
            }
        }
        if let Some(slot) = self.rows.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(Ok(rows)) => {
                    self.rows = None;
                    completions.push(Completion::Rows(rows));
                }
                Poll::Event(Err(fault)) => {
                    grana_log::error!(target: "grana::session", "{}", fault.describe("reading rows"));
                    self.rows = None;
                    completions.push(Completion::Interrupted(Notice::RowsInterrupted));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.rows = None;
                    completions.push(Completion::Interrupted(Notice::RowsInterrupted));
                }
            }
        }
        if let Some(slot) = self.materialize.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(Ok((table, values))) => {
                    self.materialize = None;
                    completions.push(Completion::Materialized { table, values });
                }
                Poll::Event(Err(fault)) => {
                    grana_log::error!(target: "grana::session", "{}", fault.describe("materializing values"));
                    self.materialize = None;
                    completions.push(Completion::Interrupted(Notice::ValuesInterrupted));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.materialize = None;
                    completions.push(Completion::Interrupted(Notice::ValuesInterrupted));
                }
            }
        }
        if let Some(slot) = self.document.as_mut() {
            stepped |= slot.stepped();
            let path = slot.path().to_path_buf();
            let hash = slot.hash();
            let target = slot.target();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.document = None;
                    completions.push(Completion::Document {
                        path,
                        hash,
                        target,
                        outcome,
                    });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.document = None;
                    completions.push(Completion::Document {
                        path,
                        hash,
                        target,
                        outcome: DocumentOutcome::Failed(Fault::InternalFault {
                            subject: "the project transfer".to_string(),
                            detail: "the worker stopped before it finished".to_string(),
                        }),
                    });
                }
            }
        }
        if let Some(slot) = self.meshes.as_mut() {
            stepped |= slot.stepped();
            let format = slot.format();
            match slot.poll() {
                Poll::Event(outcomes) => {
                    self.meshes = None;
                    completions.push(Completion::Meshes { format, outcomes });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.meshes = None;
                    completions.push(Completion::Meshes {
                        format,
                        outcomes: Vec::new(),
                    });
                }
            }
        }
        if let Some((slot, name)) = self.csv.as_mut() {
            stepped |= slot.stepped();
            let name = name.clone();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.csv = None;
                    completions.push(Completion::Csv { name, outcome });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.csv = None;
                    completions.push(Completion::Csv {
                        name,
                        outcome: Err(Fault::InternalFault {
                            subject: "the statistics export".to_string(),
                            detail: "the worker stopped before the file was written".to_string(),
                        }),
                    });
                }
            }
        }
        if let Some((slot, subject)) = self.file.as_mut() {
            stepped |= slot.stepped();
            let subject = subject.clone();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.file = None;
                    completions.push(Completion::File { subject, outcome });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.file = None;
                    completions.push(Completion::File {
                        subject,
                        outcome: Err(Fault::InternalFault {
                            subject: "the file export".to_string(),
                            detail: "the worker stopped before the file was written".to_string(),
                        }),
                    });
                }
            }
        }
        if let Some(slot) = self.geff.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.geff = None;
                    completions.push(Completion::Geff(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.geff = None;
                    completions.push(Completion::Geff(Err(Fault::InternalFault {
                        subject: "the graph export".to_string(),
                        detail: "the worker stopped before the file was written".to_string(),
                    })));
                }
            }
        }
        if let Some(slot) = self.localizations.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.localizations = None;
                    completions.push(Completion::Localizations(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.localizations = None;
                    completions.push(Completion::Localizations(Err(Fault::InternalFault {
                        subject: "the localization export".to_string(),
                        detail: "the worker stopped before the file was written".to_string(),
                    })));
                }
            }
        }
        if let Some(slot) = self.provenance.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.provenance = None;
                    completions.push(Completion::Provenance(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.provenance = None;
                    completions.push(Completion::Provenance(Err(Fault::InternalFault {
                        subject: "the provenance export".to_string(),
                        detail: "the worker stopped before the crate was written".to_string(),
                    })));
                }
            }
        }
        if let Some(slot) = self.package.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.package = None;
                    completions.push(Completion::Package(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.package = None;
                    completions.push(Completion::Package(Err(Fault::InternalFault {
                        subject: "the package export".to_string(),
                        detail: "the worker stopped before the package was written".to_string(),
                    })));
                }
            }
        }
        if let Some(slot) = self.dataset.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    let subject = slot.subject();
                    self.dataset = None;
                    completions.push(Completion::Dataset { subject, outcome });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    let subject = slot.subject();
                    self.dataset = None;
                    completions.push(Completion::Dataset {
                        subject,
                        outcome: Err(Fault::InternalFault {
                            subject: "the dataset export".to_string(),
                            detail: "the worker stopped before the image was written".to_string(),
                        }),
                    });
                }
            }
        }
        if let Some(slot) = self.spatialdata.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    let subject = slot.subject();
                    self.spatialdata = None;
                    completions.push(Completion::SpatialData { subject, outcome });
                }
                Poll::Empty => {}
                Poll::Closed => {
                    let subject = slot.subject();
                    self.spatialdata = None;
                    completions.push(Completion::SpatialData {
                        subject,
                        outcome: Err(Fault::InternalFault {
                            subject: "the SpatialData export".to_string(),
                            detail: "the worker stopped before the store was written".to_string(),
                        }),
                    });
                }
            }
        }
        if let Some(slot) = self.montage.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.montage = None;
                    completions.push(Completion::Montage(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.montage = None;
                    completions.push(Completion::Montage(Err(Fault::InternalFault {
                        subject: "the plate montage".to_string(),
                        detail: "the worker stopped before the sheet was written".to_string(),
                    })));
                }
            }
        }
        if let Some(slot) = self.superres.as_mut() {
            stepped |= slot.stepped();
            match slot.poll() {
                Poll::Event(outcome) => {
                    self.superres = None;
                    completions.push(Completion::Superres(outcome));
                }
                Poll::Empty => {}
                Poll::Closed => {
                    self.superres = None;
                    completions.push(Completion::Superres(Err(Fault::InternalFault {
                        subject: "the super-resolution export".to_string(),
                        detail: "the worker stopped before the image was written".to_string(),
                    })));
                }
            }
        }
        if let Some(previews) = self.previews.as_mut() {
            stepped |= previews.poll();
            if let Some(detail) = previews.take_missing() {
                completions.push(Completion::Interrupted(Notice::ThumbnailFailed(detail)));
            }
        }
        let mut autosaved = None;
        if let Some(slot) = self.autosave.as_mut() {
            match crate::task::folded(slot.poll(), "the autosave") {
                Poll::Event(outcome) => autosaved = Some(outcome),
                Poll::Empty => {}
                Poll::Closed => {
                    autosaved = Some(Err(Fault::InternalFault {
                        subject: "the autosave".to_string(),
                        detail: "the worker stopped".to_string(),
                    }));
                }
            }
        }
        if let Some(outcome) = autosaved {
            self.autosave = None;
            completions.push(Completion::Autosave(outcome));
            stepped = true;
        }
        stepped |= self.poll_channels(&mut completions);
        (completions, stepped)
    }

    fn poll_channels(&mut self, completions: &mut Vec<Completion>) -> bool {
        let mut repaint = false;
        let mut index = 0;
        while index < self.channels.len() {
            let outcome = match self.channels[index].poll() {
                Poll::Event(outcome) => Some(outcome),
                Poll::Empty => None,
                Poll::Closed => Some(Err(Fault::InternalFault {
                    subject: "a derived channel".to_string(),
                    detail: "the worker stopped before it was calibrated".to_string(),
                })),
            };
            match outcome {
                Some(outcome) => {
                    let pending = self.channels.remove(index);
                    completions.push(Completion::Channel(pending, outcome));
                    repaint = true;
                }
                None => index += 1,
            }
        }
        repaint
    }

    pub(super) fn busy(&self) -> bool {
        self.measure.is_some()
            || self.rows.is_some()
            || self.materialize.is_some()
            || self.plot.is_some()
            || self.writing()
            || self.transferring()
            || self.autosaving()
            || self.batch.is_some()
            || !self.channels.is_empty()
    }

    pub(super) fn writing(&self) -> bool {
        self.meshes.is_some()
            || self.csv.is_some()
            || self.file.is_some()
            || self.geff.is_some()
            || self.localizations.is_some()
            || self.provenance.is_some()
            || self.package.is_some()
            || self.dataset.is_some()
            || self.spatialdata.is_some()
            || self.montage.is_some()
            || self.superres.is_some()
    }

    pub(super) fn transferring(&self) -> bool {
        self.document.is_some()
    }

    pub(super) fn measuring(&self) -> bool {
        self.measure.is_some()
    }

    pub(super) fn plotting(&self) -> bool {
        self.plot.is_some()
    }

    pub(super) fn listing(&self) -> bool {
        self.rows.is_some()
    }

    pub(super) fn materializing(&self) -> bool {
        self.materialize.is_some()
    }

    pub(super) fn start_previews(&mut self, previews: Previews) {
        if self.previews.is_none() {
            self.previews = Some(previews);
        }
    }

    pub(super) fn previews(&self) -> Option<&Previews> {
        self.previews.as_ref()
    }

    pub(super) fn previewing(&self) -> bool {
        self.previews
            .as_ref()
            .is_some_and(|previews| !previews.closed())
    }

    pub(super) fn clear_previews(&mut self) {
        self.previews = None;
    }

    pub(super) fn start_autosave(&mut self, task: Progress<Result<RecoveryEntry, Fault>>) {
        self.autosave = Some(task);
    }

    pub(super) fn autosaving(&self) -> bool {
        self.autosave.is_some()
    }

    pub(super) fn cancel_autosave(&mut self) {
        if let Some(mut task) = self.autosave.take() {
            task.settle();
        }
    }

    pub(super) fn start_channel(&mut self, channel: PendingChannel) {
        self.channels.push(channel);
    }

    pub(super) fn deriving(&self) -> bool {
        !self.channels.is_empty()
    }

    pub(super) fn progress(&self) -> Option<(Label, usize, usize)> {
        if let Some(meshes) = self.meshes.as_ref() {
            let (done, total) = meshes.progress();
            return Some((meshes.label(), done, total));
        }
        if let Some(provenance) = self.provenance.as_ref() {
            let (done, total) = provenance.progress();
            return Some((provenance.label(), done, total));
        }
        if let Some(package) = self.package.as_ref() {
            let (done, total) = package.progress();
            return Some((package.label(), done, total));
        }
        if let Some(montage) = self.montage.as_ref() {
            let (done, total) = montage.progress();
            return Some((montage.label(), done, total));
        }
        if let Some(dataset) = self.dataset.as_ref() {
            let (done, total) = dataset.progress();
            return Some((dataset.label(), done, total));
        }
        if let Some(spatialdata) = self.spatialdata.as_ref() {
            let (done, total) = spatialdata.progress();
            return Some((spatialdata.label(), done, total));
        }
        if let Some(superres) = self.superres.as_ref() {
            let (done, total) = superres.progress();
            return Some((superres.label(), done, total));
        }
        let writer = [
            self.geff.as_ref(),
            self.localizations.as_ref(),
            self.csv.as_ref().map(|(writer, _)| writer),
            self.file.as_ref().map(|(writer, _)| writer),
        ]
        .into_iter()
        .flatten()
        .next()?;
        let (done, total) = writer.progress();
        Some((writer.label(), done, total))
    }

    pub(super) fn document(&self) -> Option<(Label, usize, usize)> {
        let document = self.document.as_ref()?;
        let (done, total) = document.progress();
        Some((document.label(), done, total))
    }

    pub(super) fn meshes(&self) -> Option<(&[ObjectSetId], usize, usize)> {
        let meshes = self.meshes.as_ref()?;
        let (done, total) = meshes.progress();
        Some((meshes.sets(), done, total))
    }

    pub(super) fn start_measure(&mut self, request: TableRequest) {
        self.measure = Some(Measure::start(request));
    }

    pub(super) fn start_plot(&mut self, request: PlotRequest) {
        self.plot = Some(PlotJob::start(request));
    }

    pub(super) fn start_rows(&mut self, request: RowsRequest) {
        self.rows = Some(RowsJob::start(request));
    }

    pub(super) fn start_materialize(&mut self, request: MaterializeRequest) {
        self.materialize = Some(MaterializeJob::start(request));
    }

    pub(super) fn defer_csv(&mut self, path: PathBuf, key: MeasureKey, name: String) {
        self.pending_csv = Some((path, key, name));
    }

    pub(super) fn pending_csv(&self) -> bool {
        self.pending_csv.is_some()
    }

    pub(super) fn take_csv_for(&mut self, key: MeasureKey) -> Option<(PathBuf, String)> {
        if self
            .pending_csv
            .as_ref()
            .is_some_and(|(_, held, _)| *held == key)
        {
            let (path, _, name) = self.pending_csv.take().expect("the matching export exists");
            Some((path, name))
        } else {
            None
        }
    }

    pub(super) fn clear(&mut self) {
        self.measure = None;
        self.rows = None;
        self.materialize = None;
        self.plot = None;
        self.document = None;
        self.meshes = None;
        self.csv = None;
        self.file = None;
        self.geff = None;
        self.localizations = None;
        self.provenance = None;
        self.package = None;
        self.dataset = None;
        self.spatialdata = None;
        self.montage = None;
        self.batch = None;
        self.superres = None;
        self.autosave = None;
        self.channels.clear();
        self.pending_csv = None;
    }
}

impl Session {
    pub(super) fn finish(&mut self, completion: Completion) {
        match completion {
            Completion::Measure { key, table } => self.finish_measure(key, table),
            Completion::Plot { key, plot } => self.finish_plot(key, plot),
            Completion::Rows(rows) => self.finish_rows(rows),
            Completion::Interrupted(notice) => {
                self.notices.say(crate::Message::error(notice));
                self.touch();
            }
            Completion::Materialized { table, values } => {
                self.document.measure.install_materialized(&table, values);
                self.touch();
            }
            Completion::Document {
                path,
                hash,
                target,
                outcome,
            } => {
                self.finish_document(path, hash, target, outcome);
            }
            Completion::Meshes { format, outcomes } => self.finish_meshes(format, outcomes),
            Completion::Csv { name, outcome } => self.finish_csv(name, outcome),
            Completion::File { subject, outcome } => self.finish_file(subject, outcome),
            Completion::Geff(outcome) => self.finish_geff(outcome),
            Completion::Localizations(outcome) => self.finish_localizations(outcome),
            Completion::Provenance(outcome) => self.finish_provenance(outcome),
            Completion::Package(outcome) => self.finish_package(outcome),
            Completion::Dataset { subject, outcome } => self.finish_dataset(subject, outcome),
            Completion::SpatialData { subject, outcome } => {
                self.finish_spatialdata(subject, outcome)
            }
            Completion::Montage(outcome) => self.finish_montage(outcome),
            Completion::Superres(outcome) => self.finish_superres(outcome),
            Completion::Autosave(outcome) => self.finish_autosave(outcome),
            Completion::Channel(pending, outcome) => self.finish_channel(pending, outcome),
        }
    }
}
