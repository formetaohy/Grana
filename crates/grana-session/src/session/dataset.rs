use grana_i18n::Fault;
use grana_i18n::task::Label;
use grana_i18n::what::What;
use std::path::PathBuf;
use std::sync::Arc;

use grana_pipeline::Channels;
use grana_pipeline::export::{ChannelLayer, DatasetSpec, LabelLayer, Summary, cropped_levels};
use grana_volume::Level;

use crate::Inquiry;
use crate::loader::Loader;
use crate::task::{Poll, Progress};

use grana_i18n::notice::Notice;
pub(super) struct DatasetExport {
    task: Progress<Result<Summary, Fault>>,
    subject: String,
}

struct Request {
    path: PathBuf,
    name: String,
    channels: Arc<Channels>,
    layers: Vec<ChannelLayer>,
    labels: Vec<LabelLayer>,
    levels: Vec<Level>,
    origins: Vec<[u32; 3]>,
    placement: [f32; 3],
    frames: u32,
    interval: f32,
    calibration: grana_volume::Calibration,
    orientations: [Option<grana_volume::Orientation>; 3],
    drift: Vec<grana_warp::Warps>,
}

impl DatasetExport {
    fn start(request: Request) -> Self {
        let Request {
            path,
            name,
            channels,
            layers,
            labels,
            levels,
            origins,
            placement,
            frames,
            interval,
            calibration,
            orientations,
            drift,
        } = request;
        let subject = path.display().to_string();
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            grana_pipeline::write_dataset(
                DatasetSpec {
                    path,
                    name,
                    channels: layers,
                    levels,
                    origins,
                    placement,
                    frames,
                    interval,
                    calibration,
                    orientations,
                    drift,
                    labels,
                },
                &channels,
                cancel,
                progress,
            )
        });
        Self { task, subject }
    }

    pub(super) fn subject(&self) -> String {
        self.subject.clone()
    }

    pub(super) fn label(&self) -> Label {
        Label::Dataset
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn poll(&mut self) -> Poll<Result<Summary, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the dataset export");
        match &outcome {
            Poll::Event(Ok(summary)) => {
                grana_log::info!(
                    target: "grana::session",
                    path = %summary.path().display(),
                    channels = summary.channels(),
                    labels = summary.labels(),
                    frames = summary.frames(),
                    "the dataset export finished"
                );
            }
            Poll::Event(Err(fault)) => {
                grana_log::error!(target: "grana::session", detail = %fault, "the dataset export failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

impl super::Session {
    pub(super) fn export_dataset(&mut self) {
        if self.writing() {
            self.notices
                .say(crate::Message::error(Notice::ExportRunning));
            return;
        }
        if self.loading.is_some() {
            self.notices
                .say(crate::Message::error(Notice::DatasetStillOpeningCanExport));
            return;
        }
        if !self.analysis.is_empty() {
            self.notices.say(crate::Message::error(
                Notice::WaitRunningAnalysisExportingDataset,
            ));
            return;
        }
        if let Some(scene) = self.document.scene.as_mut() {
            scene.sync_masks();
        }
        let Some(channels) = self.source.as_ref().and_then(Loader::channels) else {
            self.notices.say(crate::Message::error(Notice::NoDataset));
            return;
        };
        let Some(scene) = self.document.scene.as_ref() else {
            return;
        };
        let interval = scene.dataset.frame_interval();
        if !(interval.is_finite() && interval > 0.0) {
            self.notices.say(crate::Message::error(
                Notice::DatasetDeclaresPositiveFrameInterval,
            ));
            return;
        }
        let stored = scene.dataset.pyramid().levels()[..scene.dataset.stored_levels()].to_vec();
        if stored.is_empty() {
            self.notices.say(crate::Message::error(
                Notice::DatasetHoldsStoredResolutionLevel,
            ));
            return;
        }
        let cropped = match cropped_levels(scene.region, &stored) {
            Ok(cropped) => cropped,
            Err(fault) => {
                self.notices.say(crate::Message::error(Notice::context(
                    What::Exporting,
                    scene.dataset.name(),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        let layers = ChannelLayer::of(scene);
        let labels = match scene
            .objects
            .iter()
            .map(|set| LabelLayer::of(set, &cropped.levels))
            .collect::<Result<Vec<_>, Fault>>()
        {
            Ok(labels) => labels.into_iter().flatten().collect::<Vec<_>>(),
            Err(fault) => {
                self.notices.say(crate::Message::error(Notice::context(
                    What::Exporting,
                    scene.dataset.name(),
                    Notice::fault(fault),
                )));
                return;
            }
        };
        let frames = scene.frame_count();
        let drift = (0..frames).map(|time| scene.drift_warps(time)).collect();
        let placement = scene.dataset.pyramid().placement();
        let calibration = scene.dataset.pyramid().calibration();
        let orientations = scene.dataset.pyramid().orientations();
        let name = scene.dataset.name().to_string();
        let suggested = format!("{}.ome.zarr", crate::slug(&name));
        self.ask(
            Inquiry::save(grana_i18n::dialog::export_dataset(self.language), suggested)
                .filter(
                    grana_i18n::dialog::filter_ome_zarr(self.language),
                    &["zarr"],
                )
                .filter(
                    grana_i18n::dialog::filter_ome_tiff_pyramid(self.language),
                    &["tif", "tiff"],
                ),
            move |session, path| {
                let Some(path) = path else {
                    return;
                };
                session.write_dataset(Request {
                    path,
                    name,
                    channels,
                    layers,
                    labels,
                    levels: cropped.levels,
                    origins: cropped.origins,
                    placement,
                    frames,
                    interval,
                    calibration,
                    orientations,
                    drift,
                });
            },
        );
    }

    fn write_dataset(&mut self, request: Request) {
        if self.writing() {
            self.notices
                .say(crate::Message::error(Notice::ExportRunning));
            return;
        }
        self.tasks.dataset = Some(DatasetExport::start(request));
    }

    pub(super) fn finish_dataset(&mut self, subject: String, outcome: Result<Summary, Fault>) {
        self.notices.say(match outcome {
            Ok(written) => {
                let tiff =
                    grana_archive::Format::of(written.path()) == Some(grana_archive::Format::Tiff);
                let channels = written.channels();
                let labels = written.labels();
                let frames = written.frames();
                let levels = written.levels();
                let path = written.path().display().to_string();
                crate::Message::info(match (written.cropped(), tiff) {
                    (false, false) => {
                        Notice::WroteDatasetZarr(channels, labels, frames, levels, path)
                    }
                    (false, true) => {
                        Notice::WroteDatasetTiff(channels, labels, frames, levels, path)
                    }
                    (true, false) => {
                        Notice::WroteDatasetRegionZarr(channels, labels, frames, levels, path)
                    }
                    (true, true) => {
                        Notice::WroteDatasetRegionTiff(channels, labels, frames, levels, path)
                    }
                })
            }
            Err(fault) => crate::Message::error(Notice::context(
                What::Exporting,
                subject,
                Notice::fault(fault),
            )),
        });
    }
}
