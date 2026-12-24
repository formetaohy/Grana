use std::sync::Arc;

use crate::calibration::Settings;
use crate::stage::Stage;
use grana_analysis::localization::LocalizationReport;
use grana_base::fault::Fault;
use grana_base::sync::{Cancel, Mutex};
use grana_core::Spacing;
use grana_image::Image;
use grana_measure::ColocPair;
use grana_object::{FilamentEdit, ObjectIdSource, SpotEdit, SurfaceCut, SurfaceEdit, SurfaceSet};
use grana_protocol::ColocThresholdSpec;
use grana_scene::{
    Drifts, Job, LabelExport, LocalizationSource, ObjectFrame, ObjectSetId, ObjectSource, Revision,
    Scene,
};
use grana_store::SpillStore;

use super::Applied;
use crate::channels::Channels;
use crate::event::Event;
use crate::label;
use crate::run;

pub enum Work {
    Detect(DetectWork),
    ImportLabels(ImportLabelsWork),
    ImportLocalizations(ImportLocalizationsWork),
    DetectLocalizations(DetectLocalizationsWork),
    ImportInterop(ImportInteropWork),
    Clusters(ClustersWork),
    Localize(LocalizeWork),
    Track(TrackWork),
    Edit(EditWork),
    Relation(RelationWork),
    Coloc(ColocWork),
    ObjectColoc(ObjectColocWork),
    DistanceProfile(DistanceProfileWork),
    Label(LabelWork),
    Drift(DriftWork),
    Register(RegisterWork),
    Calibrate(CalibrateWork),
    Recut(RecutWork),
}

impl Work {
    pub fn job(&self) -> Job {
        match self {
            Self::Detect(work) => Job::Detect(work.set),
            Self::ImportLabels(work) => Job::Import(work.set),
            Self::ImportLocalizations(work) => Job::Import(work.set),
            Self::DetectLocalizations(work) => Job::Import(work.set),
            Self::ImportInterop(work) => Job::Import(work.set),
            Self::Clusters(work) => Job::Clusters(work.set),
            Self::Localize(work) => Job::Localizations(work.set),
            Self::Track(work) => Job::Track(work.set),
            Self::Edit(work) => Job::Edit(work.set),
            Self::Relation(work) => Job::Relation {
                source: work.source_set,
                target: work.target_set,
                shift: work.shift,
            },
            Self::Coloc(_) => Job::Coloc,
            Self::ObjectColoc(work) => Job::ObjectColoc(work.set),
            Self::DistanceProfile(work) => Job::DistanceProfile(work.set),
            Self::Label(work) => Job::Label(work.set),
            Self::Drift(_) => Job::Drift,
            Self::Register(_) => Job::Register,
            Self::Calibrate(_) => Job::Calibrate,
            Self::Recut(work) => Job::Recut(work.set),
        }
    }

    pub fn stage(&self) -> Stage {
        match self {
            Self::Detect(work) => work.stage.clone(),
            Self::ImportLabels(work) => work.stage.clone(),
            Self::ImportLocalizations(work) => work.stage.clone(),
            Self::DetectLocalizations(work) => work.stage.clone(),
            Self::ImportInterop(work) => work.stage.clone(),
            Self::Clusters(work) => work.stage.clone(),
            Self::Localize(work) => work.stage.clone(),
            Self::Track(work) => work.stage.clone(),
            Self::Edit(work) => work.stage.clone(),
            Self::Relation(work) => work.stage.clone(),
            Self::Coloc(work) => work.stage.clone(),
            Self::ObjectColoc(work) => work.stage.clone(),
            Self::DistanceProfile(work) => work.stage.clone(),
            Self::Label(work) => work.stage.clone(),
            Self::Drift(work) => work.stage.clone(),
            Self::Register(work) => work.stage.clone(),
            Self::Calibrate(work) => work.stage.clone(),
            Self::Recut(work) => work.stage.clone(),
        }
    }

    pub fn set(&self) -> Option<ObjectSetId> {
        match self {
            Self::Detect(work) => Some(work.set),
            Self::ImportLabels(work) => Some(work.set),
            Self::ImportLocalizations(work) => Some(work.set),
            Self::DetectLocalizations(work) => Some(work.set),
            Self::ImportInterop(work) => Some(work.set),
            Self::Clusters(work) => Some(work.set),
            Self::Localize(work) => Some(work.set),
            Self::Track(work) => Some(work.set),
            Self::Edit(work) => Some(work.set),
            Self::Relation(work) => Some(work.source_set),
            Self::Coloc(_) => None,
            Self::ObjectColoc(work) => Some(work.set),
            Self::DistanceProfile(work) => Some(work.set),
            Self::Label(work) => Some(work.set),
            Self::Drift(_) | Self::Register(_) | Self::Calibrate(_) => None,
            Self::Recut(work) => Some(work.set),
        }
    }

    pub fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        match self {
            Self::Detect(work) => work.run(cancel, sink),
            Self::ImportLabels(work) => work.run(cancel, sink),
            Self::ImportLocalizations(work) => work.run(cancel, sink),
            Self::DetectLocalizations(work) => work.run(cancel, sink),
            Self::ImportInterop(work) => work.run(cancel, sink),
            Self::Clusters(work) => work.run(cancel, sink),
            Self::Localize(work) => work.run(cancel, sink),
            Self::Track(work) => work.run(cancel, sink),
            Self::Edit(work) => work.run(cancel, sink),
            Self::Relation(work) => work.run(cancel, sink),
            Self::Coloc(work) => work.run(cancel, sink),
            Self::ObjectColoc(work) => work.run(cancel, sink),
            Self::DistanceProfile(work) => work.run(cancel, sink),
            Self::Label(work) => work.run(cancel, sink),
            Self::Drift(work) => work.run(cancel, sink),
            Self::Register(work) => work.run(cancel, sink),
            Self::Calibrate(work) => work.run(cancel, sink),
            Self::Recut(work) => work.run(cancel, sink),
        }
    }

    pub fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Progress { time, done, total } => {
                return Ok(Applied::Progress { time, done, total });
            }
            Event::Done | Event::Failed(_) => return Ok(Applied::None),
            _ => {}
        }
        match self {
            Self::Detect(work) => work.apply(scene, event),
            Self::ImportLabels(work) => work.apply(scene, event),
            Self::ImportLocalizations(work) => work.apply(scene, event),
            Self::DetectLocalizations(work) => work.apply(scene, event),
            Self::ImportInterop(work) => work.apply(scene, event),
            Self::Clusters(work) => work.apply(scene, event),
            Self::Localize(work) => work.apply(scene, event),
            Self::Track(work) => work.apply(scene, event),
            Self::Edit(work) => work.apply(scene, event),
            Self::Relation(work) => work.apply(scene, event),
            Self::Coloc(work) => work.apply(scene, event),
            Self::ObjectColoc(work) => work.apply(scene, event),
            Self::DistanceProfile(work) => work.apply(scene, event),
            Self::Label(_) => Ok(Applied::None),
            Self::Drift(work) => work.apply(scene, event),
            Self::Register(work) => work.apply(scene, event),
            Self::Calibrate(work) => work.apply(scene, event),
            Self::Recut(work) => work.apply(scene, event),
        }
    }

    pub fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        match self {
            Self::Detect(work) => work.settle(scene),
            Self::ImportLabels(work) => work.settle(scene),
            Self::ImportLocalizations(work) => work.settle(scene),
            Self::DetectLocalizations(work) => work.settle(scene),
            Self::ImportInterop(work) => work.settle(scene),
            Self::Clusters(work) => work.settle(scene),
            Self::Localize(_) => Ok(Applied::None),
            Self::Track(_) => Ok(Applied::None),
            Self::Edit(work) => work.settle(scene),
            Self::Relation(_) => Ok(Applied::None),
            Self::Coloc(work) => work.settle(scene),
            Self::ObjectColoc(work) => work.settle(scene),
            Self::DistanceProfile(work) => work.settle(scene),
            Self::Label(work) => work.settle(scene),
            Self::Drift(_) | Self::Register(_) | Self::Calibrate(_) | Self::Recut(_) => {
                Ok(Applied::None)
            }
        }
    }
}

pub struct DetectWork {
    set: ObjectSetId,
    stage: Stage,
    channels: Arc<Channels>,
    job: Mutex<Option<DetectJob>>,
}

pub(super) enum DetectJob {
    Detect(run::DetectRequest),
    Segment(run::SegmentRequest),
    Grow(run::GrowRequest),
}

impl DetectWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        job: DetectJob,
    ) -> Self {
        Self {
            set,
            stage: Stage::Detecting(name),
            channels,
            job: Mutex::new(Some(job)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let job = self
            .job
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay detection runs once");
        match job {
            DetectJob::Detect(request) => run::detect(&self.channels, request, cancel, sink),
            DetectJob::Segment(request) => run::segment(&self.channels, request, cancel, sink),
            DetectJob::Grow(request) => run::grow(&self.channels, request, cancel, sink),
        }
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Frame { time, frame } = event {
            scene.install(self.set, time, frame)?;
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        scene.end_replace(self.set);
        scene.align(self.set);
        scene.apply_curation(self.set)?;
        Ok(Applied::None)
    }
}

pub struct ImportLabelsWork {
    set: ObjectSetId,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::ImportRequest>>,
}

impl ImportLabelsWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: run::ImportRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::Importing(name),
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay import runs once");
        run::import(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Frame { time, frame } = event {
            scene.install(self.set, time, frame)?;
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        scene.align(self.set);
        scene.apply_curation(self.set)?;
        Ok(Applied::None)
    }
}

pub struct ImportLocalizationsWork {
    set: ObjectSetId,
    name: String,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::LocalizationRequest>>,
}

impl ImportLocalizationsWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: run::LocalizationRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::ImportingLocalizations(name.clone()),
            name,
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay localization import runs once");
        run::localization(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Frame { time, frame } => {
                scene.install(self.set, time, frame)?;
            }
            Event::Localization {
                pixel,
                width,
                height,
                volume,
                photons,
                alignment,
            } => {
                let spec = grana_object::LocalizationSpec::cover(scene.frame_count());
                scene.set_localization(
                    self.set,
                    LocalizationSource::new(pixel, width, height, volume, photons, spec),
                );
                scene.objects.align(self.set, alignment);
            }
            _ => {}
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        if scene
            .objects
            .get(self.set)
            .is_none_or(|object| object.localization().is_none())
        {
            return Err(Fault::LocalizationEmpty {
                name: self.name.clone(),
            });
        }
        scene.align(self.set);
        scene.rebuild_molecule_tracks(self.set)?;
        scene.apply_curation(self.set)?;
        Ok(Applied::None)
    }
}

pub struct DetectLocalizationsWork {
    set: ObjectSetId,
    name: String,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::DetectLocalizationRequest>>,
}

impl DetectLocalizationsWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: run::DetectLocalizationRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::Detecting(name.clone()),
            name,
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay localization detection runs once");
        run::detect_localization(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Frame { time, frame } => {
                scene.install(self.set, time, frame)?;
            }
            Event::Localization {
                pixel,
                width,
                height,
                volume,
                photons,
                alignment,
            } => {
                let spec = grana_object::LocalizationSpec::cover(scene.frame_count());
                scene.set_localization(
                    self.set,
                    LocalizationSource::new(pixel, width, height, volume, photons, spec),
                );
                scene.objects.align(self.set, alignment);
            }
            _ => {}
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        if scene
            .objects
            .get(self.set)
            .is_none_or(|object| object.localization().is_none())
        {
            return Err(Fault::LocalizationDetectEmpty {
                name: self.name.clone(),
            });
        }
        scene.align(self.set);
        scene.rebuild_molecule_tracks(self.set)?;
        scene.apply_curation(self.set)?;
        Ok(Applied::None)
    }
}

pub struct ImportInteropWork {
    set: ObjectSetId,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::InteropRequest>>,
}

impl ImportInteropWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: run::InteropRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::Importing(name),
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay graph import runs once");
        run::interop(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Frame { time, frame } => {
                scene.install(self.set, time, frame)?;
            }
            Event::Tracks(tracks) => {
                scene.install_tracks(self.set, tracks)?;
            }
            _ => {}
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        scene.align(self.set);
        scene.apply_curation(self.set)?;
        Ok(Applied::None)
    }
}

pub struct ClustersWork {
    set: ObjectSetId,
    name: String,
    stage: Stage,
    request: Mutex<Option<run::LocalizationClusterRequest>>,
}

impl ClustersWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        request: run::LocalizationClusterRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::Clustering(name.clone()),
            name,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay clustering runs once");
        run::localization_cluster(request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        let Event::LocalizationClusters {
            set,
            revision,
            clusters,
        } = event
        else {
            return Ok(Applied::None);
        };
        if set != self.set
            || scene.objects.get(set).map(|object| object.revision()) != Some(revision)
        {
            return Ok(Applied::Stale);
        }
        scene.install_molecules(self.set, clusters.groups(), clusters.times())?;
        Ok(Applied::Clusters {
            set: self.set,
            localizations: clusters.localizations(),
            molecules: clusters.molecules(),
        })
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        let clustered = scene
            .objects
            .get(self.set)
            .and_then(|object| object.localization())
            .is_some_and(|source| source.clustered());
        if !clustered {
            return Err(Fault::MoleculeNone {
                name: self.name.clone(),
            });
        }
        Ok(Applied::None)
    }
}

pub struct LocalizeWork {
    set: ObjectSetId,
    stage: Stage,
    request: Mutex<Option<run::LocalizationReportRequest>>,
}

impl LocalizeWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        request: run::LocalizationReportRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::SuperResolutionRender(name),
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay localization report runs once");
        run::localization_report(request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        let Event::LocalizationReport {
            set,
            revision,
            report,
        } = event
        else {
            return Ok(Applied::None);
        };
        if set != self.set || !report_current(scene, set, revision, &report) {
            return Ok(Applied::Stale);
        }
        let Some((color, opacity)) = scene
            .objects
            .get(set)
            .map(|object| (object.color(), object.opacity()))
        else {
            return Ok(Applied::Stale);
        };
        let stack = report.stack();
        if let Some(preview) = stack.preview(stack.count() / 2) {
            let overlay = run::localization_overlay(&preview, color, opacity);
            scene.overlays.set(set, overlay);
        }
        Ok(Applied::Report {
            set,
            revision,
            report,
        })
    }
}

pub fn report_current(
    scene: &Scene,
    set: ObjectSetId,
    revision: Revision,
    report: &LocalizationReport,
) -> bool {
    let Some(object) = scene.objects.get(set) else {
        return false;
    };
    let Some(source) = object.localization() else {
        return false;
    };
    object.revision() == revision
        && report.spec() == source.spec().fitted(scene.frame_count())
        && report.region() == scene.region_scope()
}

pub struct TrackWork {
    set: ObjectSetId,
    params: grana_object::TrackParams,
    spacing: Spacing,
    frame_interval: f32,
    stage: Stage,
    frames: Mutex<Option<Vec<Vec<grana_object::TrackDetection>>>>,
}

impl TrackWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        params: grana_object::TrackParams,
        spacing: Spacing,
        frame_interval: f32,
        frames: Vec<Vec<grana_object::TrackDetection>>,
    ) -> Self {
        Self {
            set,
            params,
            spacing,
            frame_interval,
            stage: Stage::Tracking(name),
            frames: Mutex::new(Some(frames)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let frames = self
            .frames
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay tracking runs once");
        run::tracks(
            frames,
            self.params,
            self.spacing,
            self.frame_interval,
            cancel,
            sink,
        );
        Ok(())
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Tracks(tracks) = event {
            scene.install_tracks(self.set, tracks)?;
        }
        Ok(Applied::None)
    }
}

pub struct EditWork {
    set: ObjectSetId,
    stage: Stage,
    channels: Arc<Channels>,
    store: Arc<SpillStore>,
    objects: ObjectSource,
    voxel: Spacing,
    level: usize,
    measured: usize,
    ids: ObjectIdSource,
    drifts: Drifts,
    kind: EditKind,
}

pub(super) struct EditTarget {
    pub(super) set: ObjectSetId,
    pub(super) name: String,
    pub(super) channels: Arc<Channels>,
    pub(super) store: Arc<SpillStore>,
    pub(super) objects: ObjectSource,
    pub(super) voxel: Spacing,
    pub(super) level: usize,
    pub(super) measured: usize,
    pub(super) ids: ObjectIdSource,
    pub(super) drifts: Drifts,
}

enum EditKind {
    Edited {
        edits: Vec<SurfaceEdit>,
    },
    FilamentEdited {
        edits: Vec<FilamentEdit>,
    },
    Spined {
        edits: Vec<grana_object::SpineEdit>,
    },
    SpotEdited {
        edits: Vec<SpotEdit>,
    },
    Masked {
        channel: usize,
        strokes: Vec<grana_object::MaskEdit>,
        drifts: Drifts,
    },
}

impl EditWork {
    pub(super) fn edited(target: EditTarget, edits: Vec<SurfaceEdit>) -> Self {
        Self {
            set: target.set,
            stage: Stage::Editing(target.name),
            channels: target.channels,
            store: target.store,
            objects: target.objects,
            voxel: target.voxel,
            level: target.level,
            measured: target.measured,
            ids: target.ids,
            drifts: target.drifts,
            kind: EditKind::Edited { edits },
        }
    }

    pub(super) fn filament_edited(target: EditTarget, edits: Vec<FilamentEdit>) -> Self {
        Self {
            set: target.set,
            stage: Stage::Editing(target.name),
            channels: target.channels,
            store: target.store,
            objects: target.objects,
            voxel: target.voxel,
            level: target.level,
            measured: target.measured,
            ids: target.ids,
            drifts: target.drifts,
            kind: EditKind::FilamentEdited { edits },
        }
    }

    pub(super) fn spined(target: EditTarget, edits: Vec<grana_object::SpineEdit>) -> Self {
        Self {
            set: target.set,
            stage: Stage::Editing(target.name),
            channels: target.channels,
            store: target.store,
            objects: target.objects,
            voxel: target.voxel,
            level: target.level,
            measured: target.measured,
            ids: target.ids,
            drifts: target.drifts,
            kind: EditKind::Spined { edits },
        }
    }

    pub(super) fn spot_edited(target: EditTarget, edits: Vec<SpotEdit>) -> Self {
        Self {
            set: target.set,
            stage: Stage::Editing(target.name),
            channels: target.channels,
            store: target.store,
            objects: target.objects,
            voxel: target.voxel,
            level: target.level,
            measured: target.measured,
            ids: target.ids,
            drifts: target.drifts,
            kind: EditKind::SpotEdited { edits },
        }
    }

    pub(super) fn masked(
        target: EditTarget,
        channel: usize,
        strokes: Vec<grana_object::MaskEdit>,
        drifts: Drifts,
    ) -> Self {
        Self {
            set: target.set,
            stage: Stage::Editing(target.name),
            channels: target.channels,
            store: target.store,
            objects: target.objects,
            voxel: target.voxel,
            level: target.level,
            measured: target.measured,
            ids: target.ids,
            drifts: target.drifts,
            kind: EditKind::Masked {
                channel,
                strokes,
                drifts,
            },
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let frames = match &self.kind {
            EditKind::Edited { edits } => run::edit(
                &self.objects,
                edits,
                self.voxel,
                Some(&self.store),
                &self.ids,
            )?,
            EditKind::FilamentEdited { edits } => run::filament_edit(
                &self.objects,
                edits,
                self.level,
                self.measured,
                self.voxel,
                &self.ids,
            )?,
            EditKind::Spined { edits } => run::spine_edit(
                &self.channels,
                &self.drifts,
                &self.objects,
                edits,
                self.voxel,
                &self.ids,
                cancel,
            )?,
            EditKind::SpotEdited { edits } => run::spot_edit(
                &self.objects,
                edits,
                self.level,
                self.measured,
                self.voxel,
                &self.ids,
            )?,
            EditKind::Masked {
                channel,
                strokes,
                drifts,
            } => {
                let request = run::MaskRequest {
                    channel: *channel,
                    strokes,
                    drifts,
                };
                run::mask(&self.channels, &self.objects, self.voxel, &request, cancel)?
            }
        };
        let total = frames.len().max(1);
        sink(Event::Progress {
            time: 0,
            done: 0,
            total,
        });
        for (done, (time, frame)) in frames.into_iter().enumerate() {
            if cancel.cancelled() {
                return Ok(());
            }
            match frame {
                Some(frame) => {
                    let frame = Arc::try_unwrap(frame).unwrap_or_else(|shared| (*shared).clone());
                    sink(Event::Frame { time, frame });
                }
                None => sink(Event::Cleared { time }),
            }
            sink(Event::Progress {
                time: 0,
                done: done + 1,
                total,
            });
        }
        sink(Event::Done);
        Ok(())
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Frame { time, frame } => {
                scene.install(self.set, time, frame)?;
            }
            Event::Cleared { time } => {
                scene.install_optional(self.set, time, None)?;
            }
            _ => {}
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        scene.clear_tracks(self.set);
        Ok(Applied::None)
    }
}

pub struct RelationWork {
    source_set: ObjectSetId,
    target_set: ObjectSetId,
    shift: i32,
    source: ObjectSource,
    target: ObjectSource,
    request: run::RelationRequest,
    stage: Stage,
}

pub(super) struct RelationSpec {
    pub(super) source_set: ObjectSetId,
    pub(super) target_set: ObjectSetId,
    pub(super) shift: i32,
    pub(super) source: ObjectSource,
    pub(super) target: ObjectSource,
    pub(super) request: run::RelationRequest,
    pub(super) source_name: String,
    pub(super) target_name: String,
}

impl RelationWork {
    pub(super) fn new(spec: RelationSpec) -> Self {
        Self {
            source_set: spec.source_set,
            target_set: spec.target_set,
            shift: spec.shift,
            source: spec.source,
            target: spec.target,
            request: spec.request,
            stage: Stage::Relating {
                source: spec.source_name,
                target: spec.target_name,
            },
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        run::relation(&self.source, &self.target, self.request, cancel, sink);
        Ok(())
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Relation { time, frame } = event {
            scene.install_relation(self.source_set, self.target_set, self.shift, time, frame);
        }
        Ok(Applied::None)
    }
}

pub struct ColocWork {
    pair: ColocPair,
    thresholds: Option<ColocThresholdSpec>,
    first: String,
    second: String,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::ColocRequest>>,
}

pub(super) struct ColocFields {
    pub(super) pair: ColocPair,
    pub(super) thresholds: Option<ColocThresholdSpec>,
    pub(super) first: String,
    pub(super) second: String,
    pub(super) channels: Arc<Channels>,
    pub(super) request: run::ColocRequest,
}

impl ColocWork {
    pub(super) fn new(fields: ColocFields) -> Self {
        let ColocFields {
            pair,
            thresholds,
            first,
            second,
            channels,
            request,
        } = fields;
        Self {
            pair,
            thresholds,
            stage: Stage::Colocalizing {
                first: first.clone(),
                second: second.clone(),
            },
            first,
            second,
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay colocalization runs once");
        run::coloc(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Coloc { series, .. } = event {
            let resolved = self.thresholds.as_ref().map(|rule| {
                rule.resolve(&series).unwrap_or_else(|detail| {
                    grana_base::warn!(
                        target: "grana::coloc",
                        detail = %detail,
                        "Costes threshold unavailable; using Otsu thresholds"
                    );
                    grana_base::alert!(
                        "warn coloc Costes threshold unavailable; using Otsu thresholds ({detail})"
                    );
                    series.otsu()
                })
            });
            scene.coloc.install(*series);
            if let Some(thresholds) = resolved {
                scene.coloc.set_thresholds(thresholds);
            }
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        if scene
            .coloc
            .series()
            .is_none_or(|series| series.pair() != self.pair)
        {
            return Err(Fault::ColocNoResult {
                first: self.first.clone(),
                second: self.second.clone(),
            });
        }
        Ok(Applied::None)
    }
}

pub struct ObjectColocWork {
    set: ObjectSetId,
    name: String,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<run::ObjectColocRequest>>,
}

impl ObjectColocWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: run::ObjectColocRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::ColocalizingObjects(name.clone()),
            name,
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay object colocalization runs once");
        run::object_coloc(&self.channels, request, cancel, sink)
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::ObjectColoc { coloc } = event {
            scene.install_object_coloc(self.set, *coloc);
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        let installed = scene
            .objects
            .get(self.set)
            .is_some_and(|object| object.object_coloc().is_some());
        if !installed {
            return Err(Fault::ObjectColocNoResult {
                name: self.name.clone(),
            });
        }
        Ok(Applied::None)
    }
}

pub struct DistanceProfileWork {
    set: ObjectSetId,
    stage: Stage,
    channels: Arc<Channels>,
    request: Mutex<Option<crate::distance_profile::DistanceProfileRequest>>,
}

impl DistanceProfileWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        channels: Arc<Channels>,
        request: crate::distance_profile::DistanceProfileRequest,
    ) -> Self {
        Self {
            set,
            stage: Stage::DistanceProfile(name),
            channels,
            request: Mutex::new(Some(request)),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let request = self
            .request
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a distance profile work runs once");
        let profile = crate::distance_profile::compute(
            &self.channels,
            request,
            cancel,
            &mut |time, done, total| {
                sink(Event::Progress { time, done, total });
            },
        )?;
        sink(Event::DistanceProfile {
            profile: Box::new(profile),
        });
        sink(Event::Done);
        Ok(())
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::DistanceProfile { profile } = event {
            scene.install_distance_profile(self.set, *profile);
        }
        Ok(Applied::None)
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        if scene.distance_profile(self.set).is_none() {
            return Err(Fault::DistanceProfileEmpty);
        }
        Ok(Applied::None)
    }
}

pub struct LabelWork {
    set: ObjectSetId,
    stage: Stage,
    job: Mutex<Option<label::Job>>,
    written: Mutex<Option<grana_format::zarr::Written>>,
}

impl LabelWork {
    pub(super) fn new(set: ObjectSetId, name: String, job: label::Job) -> Self {
        Self {
            set,
            stage: Stage::LabelImage(name),
            job: Mutex::new(Some(job)),
            written: Mutex::new(None),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let job = self
            .job
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay label export runs once");
        let mut reported = 0usize;
        let written = job.write(cancel, &mut |done, total| {
            if done >= reported || reported == 0 {
                reported = done;
                sink(Event::Progress {
                    time: 0,
                    done,
                    total,
                });
            }
        })?;
        *self.written.lock_or_reset(|slot| *slot = None) = Some(written);
        sink(Event::Done);
        Ok(())
    }

    fn settle(&self, scene: &mut Scene) -> Result<Applied, Fault> {
        let written = self
            .written
            .lock_or_reset(|slot| *slot = None)
            .take()
            .ok_or_else(|| Fault::external("the label export did not write a store".to_string()))?;
        let path = written.path().display().to_string();
        scene.set_label_export(
            self.set,
            Some(LabelExport::new(
                path.clone(),
                u32::try_from(written.frames()).expect("a label store holds fewer than 4G frames"),
                u32::try_from(written.labels()).expect("a label store holds fewer than 4G labels"),
            )),
        );
        Ok(Applied::Label {
            set: self.set,
            path,
            name: written.name().to_string(),
            frames: written.frames(),
            labels: written.labels(),
        })
    }
}

enum DriftJob {
    Frames {
        channels: Arc<Channels>,
        request: run::DriftRequest,
    },
    Localizations(run::LocalizationDriftRequest),
}

pub struct DriftWork {
    stage: Stage,
    job: Mutex<Option<DriftJob>>,
    summary: Mutex<Option<(usize, usize)>>,
}

impl DriftWork {
    pub(super) fn frames(
        name: String,
        channels: Arc<Channels>,
        request: run::DriftRequest,
    ) -> Self {
        Self {
            stage: Stage::Aligning(name),
            job: Mutex::new(Some(DriftJob::Frames { channels, request })),
            summary: Mutex::new(None),
        }
    }

    pub(super) fn localizations(name: String, request: run::LocalizationDriftRequest) -> Self {
        Self {
            stage: Stage::Aligning(name),
            job: Mutex::new(Some(DriftJob::Localizations(request))),
            summary: Mutex::new(None),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let job = self
            .job
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay drift runs once");
        match job {
            DriftJob::Frames { channels, request } => run::drift(&channels, request, cancel, sink),
            DriftJob::Localizations(request) => run::localization_drift(request, cancel, sink),
        }
    }

    fn apply(&self, _: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::DriftSummary { segments, fallback } => {
                *self.summary.lock_or_reset(|slot| *slot = None) = Some((segments, fallback));
                Ok(Applied::None)
            }
            Event::Drift(drift) => {
                let summary = self.summary.lock_or_reset(|slot| *slot = None).take();
                Ok(Applied::Drift { drift, summary })
            }
            _ => Ok(Applied::None),
        }
    }
}

enum RegisterJob {
    Channels {
        channels: Arc<Channels>,
        request: run::RegisterRequest,
    },
    Fiducial(run::FiducialRequest),
}

pub struct RegisterWork {
    stage: Stage,
    job: Mutex<Option<RegisterJob>>,
    summary: Mutex<Option<(usize, usize, f32)>>,
}

impl RegisterWork {
    pub(super) fn channels(
        name: String,
        channels: Arc<Channels>,
        request: run::RegisterRequest,
    ) -> Self {
        Self {
            stage: Stage::Registering(name),
            job: Mutex::new(Some(RegisterJob::Channels { channels, request })),
            summary: Mutex::new(None),
        }
    }

    pub(super) fn fiducial(name: String, request: run::FiducialRequest) -> Self {
        Self {
            stage: Stage::Registering(name),
            job: Mutex::new(Some(RegisterJob::Fiducial(request))),
            summary: Mutex::new(None),
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let job = self
            .job
            .lock_or_reset(|slot| *slot = None)
            .take()
            .expect("a replay registration runs once");
        match job {
            RegisterJob::Channels { channels, request } => {
                run::register(&channels, request, cancel, sink)
            }
            RegisterJob::Fiducial(request) => run::fiducial(request, cancel, sink),
        }
    }

    fn apply(&self, _: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Fiducial {
                channels,
                pairs,
                residual,
            } => {
                *self.summary.lock_or_reset(|slot| *slot = None) =
                    Some((channels, pairs, residual));
                Ok(Applied::None)
            }
            Event::Registration(registration) => {
                let summary = self.summary.lock_or_reset(|slot| *slot = None).take();
                Ok(Applied::Registration {
                    registration,
                    summary,
                })
            }
            _ => Ok(Applied::None),
        }
    }
}

pub struct CalibrateWork {
    stage: Stage,
    image: Arc<Image>,
    settings: Settings,
    iterations: u32,
}

impl CalibrateWork {
    pub(super) fn new(
        name: String,
        image: Arc<Image>,
        settings: Settings,
        iterations: u32,
    ) -> Self {
        Self {
            stage: Stage::Calibrating(name),
            image,
            settings,
            iterations,
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        run::calibrate(
            Arc::clone(&self.image),
            self.settings,
            self.iterations,
            cancel,
            sink,
        )
    }

    fn apply(&self, _: &mut Scene, event: Event) -> Result<Applied, Fault> {
        match event {
            Event::Calibration {
                source,
                psf,
                beads,
                iterations,
            } => Ok(Applied::Calibration {
                source,
                psf,
                beads,
                iterations,
            }),
            _ => Ok(Applied::None),
        }
    }
}

pub struct RecutWork {
    set: ObjectSetId,
    stage: Stage,
    source: ObjectSource,
    cut: SurfaceCut,
    workers: usize,
    store: Arc<SpillStore>,
    ids: ObjectIdSource,
}

impl RecutWork {
    pub(super) fn new(
        set: ObjectSetId,
        name: String,
        source: ObjectSource,
        cut: SurfaceCut,
        workers: usize,
        store: Arc<SpillStore>,
        ids: ObjectIdSource,
    ) -> Self {
        Self {
            set,
            stage: Stage::Editing(name),
            source,
            cut,
            workers,
            store,
            ids,
        }
    }

    fn run(&self, cancel: &Cancel, sink: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let total = self.source.frames() as usize;
        if total == 0 {
            sink(Event::Done);
            return Ok(());
        }
        sink(Event::Progress {
            time: 0,
            done: 0,
            total,
        });
        for time in 0..total {
            if cancel.cancelled() {
                return Ok(());
            }
            let Some(frame) = self.source.frame(time as u32)? else {
                continue;
            };
            let ObjectFrame::Surfaces(set) = frame.as_ref() else {
                continue;
            };
            let frame = grana_analysis::recut(set, self.cut, self.workers, Some(&self.store))?
                .unwrap_or_else(|| SurfaceSet::empty(set.level(), set.intensities().channels()));
            sink(Event::Frame {
                time: time as u32,
                frame: ObjectFrame::Surfaces(frame).committed(&self.ids),
            });
            if time % 8 == 0 || time + 1 == total {
                sink(Event::Progress {
                    time: time as u32,
                    done: time + 1,
                    total,
                });
            }
        }
        if cancel.cancelled() {
            return Ok(());
        }
        sink(Event::Done);
        Ok(())
    }

    fn apply(&self, scene: &mut Scene, event: Event) -> Result<Applied, Fault> {
        if let Event::Frame { time, frame } = event {
            scene.install(self.set, time, frame)?;
        }
        Ok(Applied::None)
    }
}
