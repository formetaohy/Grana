use grana_i18n::task::Label;
use grana_i18n::what::What;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use grana_format::zarr::Written;
use grana_pipeline::label::Labeling;
use grana_scene::ObjectSetId;
use grana_volume::Level;

use crate::task::{Poll, Progress};

use grana_i18n::Fault;
use grana_i18n::notice::Notice;
const LABEL_LIMIT: usize = u32::MAX as usize;
pub(super) struct Labels {
    task: Progress<Result<Written, Fault>>,
    set: ObjectSetId,
}

struct Request {
    path: PathBuf,
    group: String,
    name: String,
    frames: Vec<u32>,
    labels: usize,
    color: [f32; 3],
    opacity: f32,
    objects: grana_scene::ObjectSource,
    levels: Vec<Level>,
    title: String,
}

impl Labels {
    fn start(request: Request, set: ObjectSetId) -> Self {
        let Request {
            path,
            group,
            name,
            frames,
            labels,
            color,
            opacity,
            objects,
            levels,
            title,
        } = request;
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            let labeling = Labeling::new(objects, labels, levels, title);
            let properties = labeling.properties();
            let fill =
                |level: usize, time: u32, origin: [u32; 3], extent: [u32; 3], data: &mut [u32]| {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Fault::Cancelled.to_string());
                    }
                    labeling
                        .fill(level, time, origin, extent, data)
                        .map_err(|fault| fault.to_string())
                };
            grana_format::zarr::write_group_labels(
                &path,
                &group,
                grana_format::zarr::LabelSpec {
                    name: &name,
                    frames: &frames,
                    labels,
                    color,
                    opacity,
                    properties: &properties,
                    fill: &fill,
                    cancel,
                    progress,
                },
            )
            .map_err(|error| Fault::external(error.to_string()))
        });
        Self { task, set }
    }

    pub(super) fn label(&self) -> Label {
        Label::Labels
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn set(&self) -> ObjectSetId {
        self.set
    }

    pub(super) fn poll(&mut self) -> Poll<Result<Written, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the label export");
        match &outcome {
            Poll::Event(Ok(written)) => {
                grana_log::info!(
                    target: "grana::session",
                    path = %written.path().display(),
                    labels = written.labels(),
                    frames = written.frames(),
                    "the label export finished"
                );
            }
            Poll::Event(Err(fault)) => {
                grana_log::error!(target: "grana::session", %fault, "the label export failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

impl super::Session {
    pub(super) fn export_labels(&mut self, set: ObjectSetId) {
        match self.begin_labels(set) {
            Ok(()) => {}
            Err(fault) => self.notices.say(crate::Message::error(Notice::context(
                What::Exporting,
                self.object_name(set),
                Notice::fault(fault),
            ))),
        }
    }

    pub(super) fn export_all_labels(&mut self) {
        let Some(scene) = self.scene.as_ref() else {
            return;
        };
        if self.labels_busy() {
            self.notices
                .say(crate::Message::error(Notice::LabelExportAlreadyRunning));
            return;
        }
        if self.recipe.is_some() {
            self.notices
                .say(crate::Message::error(Notice::ProtocolReplayOwnsLabelImages));
            return;
        }
        if scene.dataset.origin() != grana_scene::Origin::Zarr {
            self.notices
                .say(crate::Message::error(Notice::LabelImagesWrittenIntoLocal));
            return;
        }
        let sets = scene
            .objects
            .iter()
            .filter(|set| set.detected() > 0)
            .map(|set| set.id())
            .collect::<Vec<_>>();
        if sets.is_empty() {
            self.notices
                .say(crate::Message::error(Notice::SceneHoldsObjectsLabel));
            return;
        }
        self.labels_queue = sets;
        self.start_next_label();
    }

    pub(super) fn start_next_label(&mut self) {
        while self.tasks.labels.is_none() {
            let Some(set) = self.labels_queue.first().copied() else {
                self.report_label_failures();
                return;
            };
            self.labels_queue.remove(0);
            if let Err(fault) = self.begin_labels(set) {
                self.labels_failed.push(fault);
                continue;
            }
            return;
        }
    }

    fn report_label_failures(&mut self) {
        if self.labels_failed.is_empty() {
            return;
        }
        let failed = std::mem::take(&mut self.labels_failed);
        self.notices
            .say(crate::Message::error(Notice::LabelEverySetFailed(
                failed
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )));
    }

    pub(super) fn begin_labels(&mut self, set: ObjectSetId) -> Result<(), Fault> {
        if self.tasks.labels.is_some() {
            return Err(Fault::LabelExportRunning);
        }
        if self
            .analysis
            .iter()
            .any(|analysis| matches!(analysis.job(), grana_scene::Job::Detect(id) | grana_scene::Job::Recut(id) if id == set))
        {
            return Err(Fault::LabelDetection);
        }
        let Some(scene) = self.scene.as_ref() else {
            return Err(Fault::DatasetNotOpen);
        };
        let Some(object) = scene.objects.get(set) else {
            return Err(Fault::SetLeft);
        };
        if scene.dataset.origin() != grana_scene::Origin::Zarr {
            return Err(Fault::LabelLocal);
        }
        let Some(path) = self
            .source
            .as_ref()
            .and_then(|loader| loader.source().path().map(PathBuf::from))
        else {
            return Err(Fault::LabelNoZarr);
        };
        let frames = (0..scene.frame_count())
            .filter(|time| object.frame_stamp(*time).is_some())
            .collect::<Vec<_>>();
        let labels = frames
            .iter()
            .map(|time| object.object_count(*time))
            .max()
            .unwrap_or(0);
        if labels == 0 {
            return Err(Fault::LabelObjects {
                name: object.name().to_string(),
            });
        }
        if labels > LABEL_LIMIT {
            return Err(Fault::LabelAddress {
                limit: LABEL_LIMIT as u32,
            });
        }
        let mut visible = false;
        for time in 0..scene.frame_count() {
            for index in 0..object.object_count(time) {
                if object.visible_object(time, index)? {
                    visible = true;
                    break;
                }
            }
            if visible {
                break;
            }
        }
        if !visible {
            return Err(Fault::LabelHidden {
                name: object.name().to_string(),
            });
        }
        let levels = scene.dataset.pyramid().levels()[..scene.dataset.stored_levels()].to_vec();
        if levels.is_empty() {
            return Err(Fault::NoStoredLevel);
        }
        let group = self
            .source
            .as_ref()
            .map(|loader| loader.source())
            .and_then(|source| source.group().map(str::to_string))
            .unwrap_or_else(|| "/".to_string());
        let request = Request {
            path,
            group: grana_format::zarr::group_path(Path::new(&group)),
            name: grana_scene::slug(object.name()),
            frames,
            labels,
            color: object.color(),
            opacity: object.opacity(),
            objects: object.source(),
            levels,
            title: object.name().to_string(),
        };
        self.tasks.labels = Some(Labels::start(request, set));
        Ok(())
    }

    pub(super) fn finish_labels(&mut self, set: ObjectSetId, outcome: Result<Written, Fault>) {
        let mut success = false;
        match outcome {
            Ok(written) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.set_label_export(
                        set,
                        Some(grana_scene::LabelExport::new(
                            written.path().display().to_string(),
                            written.frames() as u32,
                            written.labels() as u32,
                        )),
                    );
                }
                let name = written.name().to_string();
                if !self.label_images.contains(&name) {
                    self.label_images.push(name);
                    self.label_images.sort();
                }
                self.touch();
                success = true;
                self.notices.say(crate::Message::info(Notice::WroteLabels(
                    written.labels(),
                    written.frames(),
                    written.path().display().to_string(),
                )));
            }
            Err(fault) => self.labels_failed.push(fault),
        }
        let recipe = self
            .recipe
            .as_ref()
            .is_some_and(|recipe| matches!(recipe.step(), grana_protocol::Step::Labels { .. }));
        if recipe {
            if success {
                self.advance_step();
                self.drive_recipe();
            } else {
                self.abort_recipe();
            }
        } else {
            self.start_next_label();
        }
    }

    fn labels_busy(&self) -> bool {
        self.tasks.labels.is_some() || !self.labels_queue.is_empty()
    }
}
