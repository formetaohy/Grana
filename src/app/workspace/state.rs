use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_base::sync::Cancel;
use grana_core::{Fingerprint, Spacing};
use grana_figure::Figure;
use grana_image::{Format, Image, Selection, Source};
use grana_pipeline::Channels;
use grana_project::{Export, Mismatch, NamedView, Project, Source as ProjectSource, ViewState};
use grana_protocol::{NamedViewSpec, PresentationSpec, Protocol, ViewSpec};
use grana_scene::animation::{Animations, Look, Timeline};
use grana_scene::{AnnotationId, Dataset, Measure, Scene};
use grana_store::{SPILL_BUDGET, SpillStore};

use crate::app::workspace::Fault;
use crate::app::workspace::command::Command;

pub struct Workspace {
    scene: Option<Scene>,
    measure: Measure,
    views: Vec<NamedView>,
    animations: Animations,
    export: Export,
    figure: Figure,
    view: Option<ViewState>,
    image: Option<Arc<Image>>,
    channels: Option<Arc<Channels>>,
    store: Arc<SpillStore>,
    source: Option<ProjectSource>,
    fingerprint: Option<Fingerprint>,
    project: Option<PathBuf>,
    error: Option<Fault>,
}

impl Workspace {
    pub fn new() -> Self {
        Self {
            scene: None,
            measure: Measure::new(),
            views: Vec::new(),
            animations: Animations::new(Timeline::new(30, 1.0)),
            export: Export::NATIVE,
            figure: Figure::default(),
            view: None,
            image: None,
            channels: None,
            store: SpillStore::temporary(SPILL_BUDGET)
                .expect("the geometry store needs a temporary file"),
            source: None,
            fingerprint: None,
            project: None,
            error: None,
        }
    }

    pub fn open_source(source: Source, cancel: &Cancel) -> Result<Self, Fault> {
        if let Some(url) = source.url()
            && !grana_image::is_remote(url)
        {
            return Err(Fault::external(format!(
                "the remote source {url} is not an http, https or s3 url"
            )));
        }
        let mut workspace = Self::new();
        workspace.load_source(source, cancel)?;
        Ok(workspace)
    }

    pub fn open_path(path: &Path, cancel: &Cancel) -> Result<Self, Fault> {
        grana_file::recover(path)
            .map_err(|error| Fault::external(format!("failed to recover the path: {error}")))?;
        if let Some(project) = grana_project::package_project(path) {
            return Self::open_project(&project, cancel);
        }
        if grana_project::is_project(path) {
            return Self::open_project(path, cancel);
        }
        if grana_image::is_image(path) {
            return Self::open_source(Source::file(path.to_path_buf()), cancel);
        }
        Err(Fault::external(format!(
            "{} is neither a supported image nor a project",
            path.display()
        )))
    }

    fn open_project(path: &Path, cancel: &Cancel) -> Result<Self, Fault> {
        let store = SpillStore::temporary(SPILL_BUDGET)
            .map_err(|error| Fault::external(error.to_string()))?;
        let project = Project::read(path, Arc::clone(&store), cancel, &mut |_, _| {})
            .map_err(|error| Fault::external(error.to_string()))?;
        let source = match &project.source {
            ProjectSource::Synthetic { .. } => {
                return Err(Fault::external(
                    "a project cannot open a dataset that exists only in memory".to_string(),
                ));
            }
            ProjectSource::File {
                path: data,
                series,
                group,
                selection,
                spacing,
                time_pages,
                ..
            } => {
                let data = beside_project(path, data);
                let selection = Selection::from_paths(selection.iter().cloned())
                    .map_err(|error| Fault::external(error.to_string()))?;
                Source::file_series(data, *series)
                    .with_group(group.clone())
                    .with_selection(selection)
                    .with_spacing(
                        spacing.map(|values| Spacing::new(values[0], values[1], values[2])),
                    )
                    .with_time_pages(*time_pages)
            }
            ProjectSource::Remote {
                url,
                series,
                group,
                selection,
                spacing,
                ..
            } => {
                if !grana_image::is_remote(url) {
                    return Err(Fault::external(format!(
                        "the project remote source {url} is not an http, https or s3 url"
                    )));
                }
                let selection = Selection::from_paths(selection.iter().cloned())
                    .map_err(|error| Fault::external(error.to_string()))?;
                Source::remote_series(url.clone(), *series)
                    .with_group(group.clone())
                    .with_selection(selection)
                    .with_spacing(
                        spacing.map(|values| Spacing::new(values[0], values[1], values[2])),
                    )
            }
        };
        let resolved = grana_image::resolve_series(&source)
            .map_err(|error| Fault::external(error.to_string()))?;
        let image =
            Arc::new(Image::open(&resolved).map_err(|error| Fault::external(error.to_string()))?);
        let mut dataset = dataset_of(Arc::clone(&image), &resolved, image.format());
        let shape = &project.shape;
        dataset = dataset
            .with_calibration(
                Spacing::new(shape.spacing[0], shape.spacing[1], shape.spacing[2]),
                shape.calibration,
            )
            .with_frame_interval(shape.frame_interval);
        let mut scene = Scene::new(dataset);
        let fingerprint = image
            .fingerprint()
            .map_err(|error| Fault::external(error.to_string()))?;
        match project.matches(&scene.dataset, fingerprint) {
            Ok(()) => {}
            Err(Mismatch::Dataset) => {
                return Err(Fault::external(
                    "the project was written for another dataset".to_string(),
                ));
            }
            Err(Mismatch::Shape) => {
                return Err(Fault::external(
                    "the project analysis does not fit the dataset shape".to_string(),
                ));
            }
        }
        scene
            .restore(project.scene)
            .map_err(|fault| Fault::external(fault.detail().to_string()))?;
        resolve_project_paths(&mut scene, path)?;
        let mut measure = Measure::new();
        measure.restore(project.measure, &scene);
        let channels = Arc::new(Channels::analysis(Arc::clone(&image), &scene));
        let mut workspace = Self {
            scene: Some(scene),
            measure,
            views: project.views,
            animations: project.animations,
            export: project.view.export,
            figure: project.figure,
            view: Some(project.view),
            image: Some(image),
            channels: Some(channels),
            store,
            source: Some(project.source),
            fingerprint: Some(fingerprint),
            project: Some(path.to_path_buf()),
            error: None,
        };
        workspace.sync_measure();
        Ok(workspace)
    }

    fn load_source(&mut self, source: Source, _cancel: &Cancel) -> Result<(), Fault> {
        let resolved = grana_image::resolve_series(&source)
            .map_err(|error| Fault::external(error.to_string()))?;
        let image = Arc::new(
            Image::open_display(&resolved).map_err(|error| Fault::external(error.to_string()))?,
        );
        let dataset = dataset_of(Arc::clone(&image), &resolved, image.format());
        let scene = Scene::new(dataset);
        let channels = Arc::new(Channels::analysis(Arc::clone(&image), &scene));
        self.scene = Some(scene);
        self.image = Some(image);
        self.channels = Some(channels);
        self.source = project_source(&source, &resolved, self.scene.as_ref().unwrap());
        self.fingerprint = None;
        self.project = None;
        self.views.clear();
        self.measure.reset();
        self.view = None;
        self.animations = Animations::new(Timeline::new(
            30,
            frame_duration(self.scene.as_ref().expect("the scene was set")),
        ));
        self.export = Export::NATIVE;
        self.figure = Figure::default();
        Ok(())
    }

    pub fn scene(&self) -> Option<&Scene> {
        self.scene.as_ref()
    }

    pub fn image(&self) -> Option<Arc<Image>> {
        self.image.as_ref().map(Arc::clone)
    }

    pub fn measure(&self) -> &Measure {
        &self.measure
    }

    pub fn timeline(&self) -> &Timeline {
        self.animations.current()
    }

    pub fn export(&self) -> Export {
        self.export
    }

    pub fn views(&self) -> &[NamedView] {
        &self.views
    }

    pub fn project(&self) -> Option<&Path> {
        self.project.as_deref()
    }

    pub fn take_error(&mut self) -> Option<Fault> {
        self.error.take()
    }

    pub fn take_view(&mut self) -> Option<ViewState> {
        self.view.take()
    }

    pub fn store_named_view(&mut self, name: &str, view: ViewState) -> Result<(), Fault> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Fault::external(
                "a named view carries a non-empty name".to_string(),
            ));
        }
        let Some(scene) = self.scene.as_ref() else {
            return Err(Fault::external(
                "a named view is stored in an open dataset".to_string(),
            ));
        };
        let named = NamedView::new(name, view, scene.time(), scene.presentation());
        match self.views.iter().position(|held| held.name == name) {
            Some(index) => self.views[index] = named,
            None => self.views.push(named),
        }
        Ok(())
    }

    pub fn apply_named_view(&mut self, name: &str) -> Result<(), Fault> {
        let index = self
            .views
            .iter()
            .position(|view| view.name == name)
            .ok_or_else(|| Fault::external(format!("the project holds no view named `{name}`")))?;
        let named = self.views[index].clone();
        let Some(scene) = self.scene.as_mut() else {
            return Err(Fault::external("no dataset is open".to_string()));
        };
        scene
            .apply_presentation(&named.presentation)
            .map_err(|fault| Fault::external(fault.detail().to_string()))?;
        let frames = scene.frame_count();
        let time = named.time.min(frames.saturating_sub(1));
        scene.set_time(time);
        self.animations = Animations::new(named.view.timeline.clamped(frames));
        self.export = named.view.export;
        self.view = Some(ViewState {
            camera: named.view.camera,
            timeline: self.animations.current().clone(),
            export: self.export,
        });
        Ok(())
    }

    pub fn apply_look(&mut self, look: &Look) {
        if let Some(scene) = self.scene.as_mut() {
            scene.apply_look(look);
        }
    }

    pub fn ensure_identity(&mut self) -> Result<(), Fault> {
        if self.fingerprint.is_some() {
            return Ok(());
        }
        let Some(image) = self.image.as_ref() else {
            return Err(Fault::external("no dataset is open".to_string()));
        };
        let fingerprint = image
            .fingerprint()
            .map_err(|error| Fault::external(error.to_string()))?;
        self.fingerprint = Some(fingerprint);
        Ok(())
    }

    pub fn save_project(
        &mut self,
        path: &Path,
        view: ViewState,
        cancel: &Cancel,
    ) -> Result<(), Fault> {
        self.ensure_identity()?;
        if let Some(scene) = self.scene.as_mut() {
            self.measure.apply(scene);
        }
        let scene = self
            .scene
            .as_ref()
            .ok_or_else(|| Fault::external("no dataset is open".to_string()))?;
        let source = self
            .source
            .clone()
            .ok_or_else(|| Fault::external("the dataset has no project source".to_string()))?;
        let fingerprint = self
            .fingerprint
            .ok_or_else(|| Fault::external("the dataset has no fingerprint".to_string()))?;
        let project = Project::capture(
            scene,
            &self.measure,
            source,
            view,
            self.views.clone(),
            Vec::new(),
            fingerprint,
        )
        .with_animations(self.animations.clone())
        .with_figure(self.figure.clone());
        project
            .write(path, cancel, &mut |_, _| {})
            .map_err(|error| Fault::external(error.to_string()))?;
        self.project = Some(path.to_path_buf());
        Ok(())
    }

    pub fn capture_current_protocol(&mut self) -> Result<Protocol, Fault> {
        let scene = self.scene.as_ref().ok_or_else(|| {
            Fault::external("open a dataset before capturing a protocol".to_string())
        })?;
        let time = scene.time();
        let view = self.view.as_ref().map(|view| ViewSpec::of(view, time));
        let views = self
            .views
            .iter()
            .map(|named| {
                let presentation = PresentationSpec::of(&named.presentation, scene)
                    .map_err(|error| Fault::external(error.to_string()))?;
                Ok(NamedViewSpec::of(
                    named.name.clone(),
                    ViewSpec::of(&named.view, named.time),
                    presentation,
                ))
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let protocol = Protocol::capture(
            scene,
            &self.measure,
            view,
            &self.animations,
            views,
            self.fingerprint,
            None,
        )
        .map_err(|error| Fault::external(error.to_string()))?;
        let time_pages = matches!(
            &self.source,
            Some(ProjectSource::File {
                time_pages: true,
                ..
            })
        );
        protocol
            .with_time_pages(time_pages)
            .with_figure(self.figure.clone())
            .map_err(|error| Fault::external(error.to_string()))
    }

    pub fn execute(&mut self, command: Command) {
        let outcome = self.run(command);
        if let Err(fault) = outcome {
            self.error = Some(fault);
        }
    }

    fn run(&mut self, command: Command) -> Result<(), Fault> {
        match command {
            Command::SetTime(time) => self.set_time(time),
            Command::SelectChannel(index) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.select_channel(index);
                }
                Ok(())
            }
            Command::AddObject(kind) => {
                if let Some(scene) = self.scene.as_mut() {
                    let channel = scene.selected;
                    scene.add_object(kind, channel);
                }
                Ok(())
            }
            Command::RenameObject { set, name } => {
                let renamed = self
                    .scene
                    .as_mut()
                    .is_some_and(|scene| scene.rename_object(set, &name));
                if renamed {
                    Ok(())
                } else {
                    Err(Fault::external(
                        "object set names differ and must be unique".to_string(),
                    ))
                }
            }
            Command::SetObjectParams { set, params } => {
                if let Some(scene) = self.scene.as_mut()
                    && let Some(object) = scene.objects.get_mut(set)
                {
                    object.set_params(params);
                }
                Ok(())
            }
            Command::AddSegment => {
                if let Some(scene) = self.scene.as_mut() {
                    let channel = scene.selected;
                    let depth = scene.dataset.extent().z();
                    scene.add_segment(channel, grana_scene::SegmentParams::new(depth));
                }
                Ok(())
            }
            Command::SetSegment { set, params } => {
                if let Some(scene) = self.scene.as_mut()
                    && let Some(object) = scene.objects.get_mut(set)
                {
                    object.set_segment_params(params);
                }
                Ok(())
            }
            Command::AddSmoothChannel { source, sigma } => self.add_smooth_channel(source, sigma),
            Command::AddThresholdChannel { source, threshold } => {
                self.add_threshold_channel(source, threshold)
            }
            Command::AddMedianChannel { source, radius } => self.add_median_channel(source, radius),
            Command::AddMorphologyChannel {
                source,
                kind,
                radius,
            } => self.add_morphology_channel(source, kind, radius),
            Command::AddEnhanceChannel {
                source,
                kind,
                sigma,
            } => self.add_enhance_channel(source, kind, sigma),
            Command::AddBackgroundChannel { source, radius } => {
                self.add_background_channel(source, radius)
            }
            Command::AddRatioChannel {
                numerator,
                denominator,
            } => self.add_ratio_channel(numerator, denominator),
            Command::AddArithmeticChannel { terms, offset } => {
                self.add_arithmetic_channel(terms, offset)
            }
            Command::AddBooleanChannel { operator, channels } => {
                self.add_boolean_channel(operator, channels)
            }
            Command::AddDistanceChannel { source } => self.add_distance_channel(source),
            Command::AddBleachChannel { source } => self.add_bleach_channel(source),
            Command::RemoveDerivedChannel { channel } => self.remove_derived_channel(channel),
            Command::Detect(set) => self.detect(set),
            Command::Track(set) => self.track(set),
            Command::SetTrackParams { set, params } => {
                if let Some(scene) = self.scene.as_mut()
                    && let Some(object) = scene.objects.get_mut(set)
                {
                    object.set_track_params(params);
                }
                Ok(())
            }
            Command::SetChannelEnabled { channel, enabled } => {
                if let Some(scene) = self.scene.as_mut()
                    && let Some(target) = scene.channels.get_mut(channel)
                {
                    target.enabled = enabled;
                }
                Ok(())
            }
            Command::SetChannelOpacity { channel, opacity } => {
                if let Some(scene) = self.scene.as_mut()
                    && let Some(target) = scene.channels.get_mut(channel)
                {
                    target.opacity = opacity.clamp(0.0, 1.0);
                }
                Ok(())
            }
            Command::SetChannelTint { channel, tint } => {
                if let Some(scene) = self.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_tint(channel, tint);
                }
                Ok(())
            }
            Command::SetChannelProjection {
                channel,
                projection,
            } => {
                if let Some(scene) = self.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_projection(channel, projection);
                }
                Ok(())
            }
            Command::SetChannelGamma { channel, gamma } => {
                if gamma.is_finite()
                    && let Some(scene) = self.scene.as_mut()
                    && channel < scene.channels.len()
                {
                    scene.set_channel_gamma(
                        channel,
                        gamma.clamp(grana_core::GAMMA_MINIMUM, grana_core::GAMMA_MAXIMUM),
                    );
                }
                Ok(())
            }
            Command::SetChannelEqualized { channel, equalized } => {
                if let Some(scene) = self.scene.as_mut()
                    && channel < scene.channels.len()
                    && !scene.set_channel_equalized(channel, equalized)
                {
                    return Err(Fault::external(format!(
                        "channel {channel} cannot be equalized"
                    )));
                }
                Ok(())
            }
            Command::PercentileWindow(channel) => {
                if let Some(scene) = self.scene.as_mut()
                    && channel < scene.channels.len()
                    && !scene.percentile_window(channel)
                {
                    return Err(Fault::external(format!(
                        "channel {channel} holds no histogram for a percentile window"
                    )));
                }
                Ok(())
            }
            Command::SetWindow { channel, window } => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.set_window(channel, window.min(), window.max());
                }
                Ok(())
            }
            Command::ResetWindow(channel) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.reset_window(channel);
                }
                Ok(())
            }
            Command::AddPoint { at } => {
                let id = self.scene.as_mut().map(|scene| {
                    let frame = Some(scene.time());
                    scene.annotations.add_point(at, frame)
                });
                if let Some(id) = id {
                    self.sample_point(id);
                }
                Ok(())
            }
            Command::AddDistance { from, to } => {
                if let Some(scene) = self.scene.as_mut() {
                    let frame = Some(scene.time());
                    scene.annotations.add_distance(from, to, frame);
                }
                Ok(())
            }
            Command::AddAngle {
                vertex,
                first,
                second,
            } => {
                if let Some(scene) = self.scene.as_mut() {
                    let frame = Some(scene.time());
                    scene.annotations.add_angle(vertex, first, second, frame);
                }
                Ok(())
            }
            Command::AddPolyline { points } => {
                if let Some(scene) = self.scene.as_mut() {
                    let frame = Some(scene.time());
                    scene.annotations.add_polyline(points, frame);
                }
                Ok(())
            }
            Command::AddContour { points } => {
                if let Some(scene) = self.scene.as_mut() {
                    let frame = Some(scene.time());
                    scene.annotations.add_contour(points, frame);
                }
                Ok(())
            }
            Command::AddText { at, text } => {
                if let Some(scene) = self.scene.as_mut() {
                    let frame = Some(scene.time());
                    scene.annotations.add_text(at, &text, frame);
                }
                Ok(())
            }
            Command::RenameAnnotation { id, name } => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.annotations.rename(id, &name);
                }
                Ok(())
            }
            Command::SetClip(clip) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.set_clip(clip);
                }
                Ok(())
            }
            Command::SetExposure(exposure) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.exposure = exposure;
                }
                Ok(())
            }
            Command::SetShading(shading) => {
                if let Some(scene) = self.scene.as_mut() {
                    scene.shading = shading;
                }
                Ok(())
            }
            Command::SetMeasureSet(set) => {
                match (set, self.scene.as_ref()) {
                    (Some(set), Some(scene)) => {
                        if scene.objects.get(set).is_some() {
                            self.measure.select(set, scene);
                        }
                    }
                    (None, _) => self.measure.reset(),
                    _ => {}
                }
                Ok(())
            }
            Command::SetMeasureTarget(target) => {
                if let Some(scene) = self.scene.as_ref() {
                    self.measure.set_target(target, scene);
                }
                Ok(())
            }
            Command::SetMeasureGroup(group) => {
                if let Some(scene) = self.scene.as_ref() {
                    self.measure.set_group(group, scene);
                }
                Ok(())
            }
            Command::SetMeasureAggregate(aggregate) => {
                if let Some(scene) = self.scene.as_ref() {
                    self.measure.set_aggregate(aggregate, scene);
                }
                Ok(())
            }
            Command::SetMeasureScope(scope) => {
                self.measure.set_scope(scope);
                Ok(())
            }
        }
    }

    fn set_time(&mut self, time: u32) -> Result<(), Fault> {
        let Some(scene) = self.scene.as_mut() else {
            return Ok(());
        };
        if time >= scene.frame_count() {
            return Err(Fault::external(format!(
                "the frame {time} lies outside the {} frames",
                scene.frame_count()
            )));
        }
        if time != scene.time() {
            scene.set_time(time);
        }
        Ok(())
    }

    fn sync_measure(&mut self) {
        if let Some(scene) = self.scene.as_ref() {
            self.measure.set_roi(scene.region_scope());
        }
    }

    pub(crate) fn relayout_channels(&mut self) {
        if let (Some(image), Some(scene)) = (self.image.as_ref(), self.scene.as_ref()) {
            self.channels = Some(Arc::new(Channels::analysis(Arc::clone(image), scene)));
        }
    }

    pub(crate) fn analysis_channels(&self) -> Option<Arc<Channels>> {
        self.channels.as_ref().map(Arc::clone)
    }

    pub(crate) fn store(&self) -> Arc<SpillStore> {
        Arc::clone(&self.store)
    }

    pub(crate) fn scene_mut(&mut self) -> Option<&mut Scene> {
        self.scene.as_mut()
    }

    fn sample_point(&mut self, id: AnnotationId) {
        let prepared = self.scene.as_ref().and_then(|scene| {
            let annotation = scene.annotations.get(id)?;
            let at = annotation.kind().as_point()?;
            let time = annotation.sample_frame(scene.time());
            let names = scene
                .dataset
                .channels()
                .iter()
                .map(|channel| channel.name().to_string())
                .collect::<Vec<_>>();
            Some((
                at,
                time,
                scene.point_reach(),
                scene.sampling_context(time),
                names,
                scene.drift_warps(time),
            ))
        });
        let Some((at, time, reach, context, names, warps)) = prepared else {
            return;
        };
        let Some(channels) = self.channels.as_ref() else {
            return;
        };
        let sampler = grana_pipeline::points::Sampler::new(Arc::clone(channels), Cancel::new());
        let Ok(table) = grana_scene::PointSampler::sample(&sampler, time, &[at], reach, &warps)
        else {
            return;
        };
        if table.channels() != names.len() {
            return;
        }
        let values = (0..names.len())
            .map(|channel| table.object(0, channel))
            .collect::<Vec<_>>();
        let sample = grana_scene::PointSample::new(context, values);
        if let Some(scene) = self.scene.as_mut() {
            scene.annotations.set_sample(id, time, sample);
        }
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new()
    }
}

fn dataset_of(image: Arc<Image>, source: &Source, format: Option<Format>) -> Dataset {
    let pyramid = image.pyramid().clone();
    let name = image.resolved_name().to_string();
    if source.is_remote() {
        return Dataset::remote(name, pyramid);
    }
    match format {
        Some(Format::Zarr) => Dataset::zarr(name, pyramid),
        Some(Format::Tiff) => Dataset::tiff(name, pyramid),
        Some(Format::Bdv) => Dataset::bdv(name, pyramid),
        Some(Format::Czi) => Dataset::czi(name, pyramid),
        Some(Format::Dicom) => Dataset::dicom(name, pyramid),
        Some(Format::Nd2) => Dataset::nd2(name, pyramid),
        Some(Format::Lif) => Dataset::lif(name, pyramid),
        Some(Format::Mrc) => Dataset::mrc(name, pyramid),
        Some(Format::Ims) => Dataset::ims(name, pyramid),
        Some(Format::Readout | Format::Sequence | Format::Png | Format::Bmp) => {
            Dataset::readout(name, pyramid)
        }
        None => Dataset::synthetic(name, pyramid),
    }
}

fn project_source(source: &Source, resolved: &Source, scene: &Scene) -> Option<ProjectSource> {
    let name = scene.dataset.name().to_string();
    match source {
        Source::File {
            path,
            series,
            group,
            selection,
            spacing,
            time_pages,
        } => {
            let _ = resolved;
            Some(ProjectSource::File {
                name,
                path: path.clone(),
                series: *series,
                group: group.clone(),
                selection: selection.paths(),
                spacing: spacing.map(|values| [values.x(), values.y(), values.z()]),
                time_pages: *time_pages,
            })
        }
        Source::Remote {
            url,
            series,
            group,
            selection,
            spacing,
        } => Some(ProjectSource::Remote {
            name,
            url: url.clone(),
            series: *series,
            group: group.clone(),
            selection: selection.paths(),
            spacing: spacing.map(|values| [values.x(), values.y(), values.z()]),
        }),
    }
}

fn frame_duration(scene: &Scene) -> f32 {
    let frames = scene.frame_count();
    let interval = scene.dataset.frame_interval();
    let duration = if frames <= 1 {
        interval
    } else {
        interval * frames as f32
    };
    duration.clamp(1.0, Timeline::MAX_DURATION)
}

fn resolve_project_paths(scene: &mut Scene, project: &Path) -> Result<(), Fault> {
    let base = project.parent().unwrap_or_else(|| Path::new(""));
    let exports = scene
        .objects
        .iter()
        .filter_map(|set| set.label_export().map(|export| (set.id(), export.clone())))
        .collect::<Vec<_>>();
    for (id, export) in exports {
        let path = Path::new(export.path());
        if path.is_absolute() {
            continue;
        }
        let resolved = resolve_project_file(base, export.path(), "label store")?;
        scene.set_label_export(
            id,
            Some(grana_scene::LabelExport::new(
                resolved,
                export.frames(),
                export.labels(),
            )),
        );
    }
    let provenances = scene
        .objects
        .iter()
        .filter_map(|set| match set.provenance() {
            grana_scene::Provenance::Interop { file, related }
                if !Path::new(file).is_absolute() =>
            {
                Some((set.id(), file.clone(), related.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    for (id, file, related) in provenances {
        let resolved = resolve_project_file(base, &file, "imported object file")?;
        scene.set_object_provenance(
            id,
            grana_scene::Provenance::Interop {
                file: resolved,
                related,
            },
        );
    }
    Ok(())
}

fn resolve_project_file(base: &Path, text: &str, what: &str) -> Result<String, Fault> {
    let path = Path::new(text);
    if path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(Fault::external(format!(
            "the {what} {text} leaves the project folder"
        )));
    }
    Ok(base.join(path).to_string_lossy().into_owned())
}

fn beside_project(project: &Path, data: &Path) -> PathBuf {
    let packaged = grana_project::in_package(project);
    let contained = |folder: Option<&Path>, candidate: &Path| {
        if !packaged {
            return true;
        }
        let Some(folder) = folder else {
            return false;
        };
        let (Ok(root), Ok(resolved)) = (folder.canonicalize(), candidate.canonicalize()) else {
            return false;
        };
        resolved.starts_with(&root)
    };
    let folder = project.parent();
    if data.is_absolute() && data.exists() && contained(folder, data) {
        return data.to_path_buf();
    }
    let Some(folder) = folder else {
        return data.to_path_buf();
    };
    let relative = folder.join(data);
    if relative.exists() && contained(Some(folder), &relative) {
        return relative;
    }
    let Some(name) = data.file_name() else {
        return data.to_path_buf();
    };
    let beside = folder.join(name);
    if packaged || beside.exists() {
        beside
    } else {
        data.to_path_buf()
    }
}
