use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::app::recipe::RenderParams;
use crate::app::workspace::{Command, Workspace};
use glam::Vec3;
use grana_base::fault::Fault;
use grana_core::{Convention, Projection, Spacing};
use grana_display::{Camera, OutputSize};
use grana_image::Selection;
use grana_offscreen::{Offline, Outcome, Plan, Pose, Task};
use grana_pipeline::Channels;
use grana_project::ViewState;
use grana_scene::Scene;
use grana_scene::animation::Timeline;

use crate::Error;
use crate::bricks::ImageBricks;
use crate::command::RenderArgs;

pub(crate) struct Request {
    pub input: String,
    pub output: PathBuf,
    pub series: usize,
    pub series_explicit: bool,
    pub layout: Option<grana_figure::PlateLayout>,
    pub filter: crate::plate::PlateFilter,
    pub group: Option<String>,
    pub selection: Selection,
    pub time_pages: bool,
    pub spacing: Option<Spacing>,
    pub shapes: Option<String>,
    pub points: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame: Option<u32>,
    pub view: Option<String>,
    pub lineage: Option<String>,
    pub transparent: bool,
    pub projection: Option<Projection>,
    pub convention: Option<Convention>,
    pub params: Option<PathBuf>,
    pub write_params: Option<PathBuf>,
    pub save_view: Option<String>,
    pub budget: Option<u64>,
    pub memory_budget: Option<u64>,
    pub jobs: Option<usize>,
    pub resume: bool,
    pub dry_run: bool,
    pub await_identity: bool,
}

pub(crate) enum RenderRun {
    Rendered {
        path: PathBuf,
        metrics: Box<RenderMetrics>,
        fingerprint: String,
    },
    Planned(grana_artifact::plan::Plan),
    UpToDate(grana_artifact::plan::Plan),
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DecodeMetrics {
    pub decoded_bytes: u64,
    pub requested_bytes: u64,
    pub blocks: u64,
    pub amplification: f32,
    pub spent_ms: f64,
    pub loading_ms: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RenderMetrics {
    pub open_ms: f64,
    pub start_ms: f64,
    pub render_ms: f64,
    pub decode: Option<DecodeMetrics>,
    pub passes: Option<grana_render::Profile>,
    pub statistics: grana_render::Statistics,
    pub probe_hits: u64,
    pub probe_misses: u64,
    pub peak_gpu_bytes: u64,
    pub budget_bytes: u64,
    pub resumed_frames: u32,
    pub encode_ms: f64,
    pub write_ms: f64,
    pub chunks: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DestinationKind {
    Image,
    Figure,
    Lineage,
    Movie,
    Sequence,
}

impl DestinationKind {
    fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Figure => "figure",
            Self::Lineage => "lineage",
            Self::Movie => "movie",
            Self::Sequence => "sequence",
        }
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub(crate) fn command(arguments: RenderArgs) -> Result<String, Error> {
    let budget = crate::resources::mib_bytes(
        arguments.resources.gpu_budget,
        "--gpu-budget",
        "pass --gpu-budget 512",
    )?;
    let memory = crate::resources::mib_bytes(
        arguments.resources.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
    )?;
    let jobs =
        crate::resources::job_limit(arguments.resources.jobs, 16, "--jobs", "pass --jobs 1..16")?;
    if let Some(limit) = jobs {
        grana_base::exec::limit(limit);
    }
    let limits = crate::resources::Limits {
        gpu: Some(budget.unwrap_or(grana_render::DEFAULT_BUDGET)),
        memory,
    };
    let time_pages = arguments.selection.time_pages;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let filter = crate::plate::PlateFilter::new(&arguments.plate.well, arguments.plate.field)?;
    let layout = arguments.layout.map(|layout| layout.layout());
    let request = Request {
        input: arguments.input,
        output: arguments.output,
        series: arguments.series.unwrap_or(0),
        series_explicit: arguments.series.is_some(),
        layout,
        filter,
        group,
        selection,
        time_pages,
        spacing,
        shapes: arguments.shapes,
        points: arguments.points,
        width: arguments.width,
        height: arguments.height,
        frame: arguments.frame,
        view: arguments.view,
        lineage: arguments.lineage,
        transparent: arguments.transparent,
        projection: arguments.projection.map(|value| value.projection()),
        convention: arguments.convention.map(|value| value.convention()),
        params: arguments.params,
        write_params: arguments.write_params,
        save_view: arguments.save_view,
        budget,
        memory_budget: memory,
        jobs,
        resume: arguments.resume,
        dry_run: arguments.execution.dry_run,
        await_identity: false,
    };
    match run_measured_with(&request) {
        Ok(RenderRun::Rendered {
            path,
            metrics,
            fingerprint,
        }) => {
            if let Err(error) =
                grana_artifact::record_path_with("render", &path, Some(&fingerprint))
            {
                let detail = format!("the render finished but {error}");
                crate::resources::report(limits);
                return Err(Error::failed(detail)
                    .coded(crate::Code::Output)
                    .with_hint(Some("check the output folder permissions")));
            }
            crate::resources::report(limits);
            grana_base::info!(target: "crate::render", output = %path.display(), "the render finished");
            if metrics.resumed_frames > 0 {
                grana_base::alert!(
                    "note resumed {} frames from verified checkpoints",
                    metrics.resumed_frames
                );
            }
            Ok(format!("{}\n", path.display()))
        }
        Ok(RenderRun::Planned(plan)) => Ok(crate::plan::dry_run(&plan)),
        Ok(RenderRun::UpToDate(plan)) => Ok(crate::plan::up_to_date(&plan)),
        Err(fault) => {
            if fault != Fault::Cancelled {
                crate::resources::evict_decode();
                crate::resources::report(limits);
            }
            grana_base::error!(target: "crate::render", detail = %fault, "the render failed");
            let notes = match fault == Fault::Cancelled {
                true => Vec::new(),
                false => recovery_notes(&request),
            };
            let resumable = matches!(
                classify(&request.output, request.lineage.is_some()),
                Ok(DestinationKind::Movie | DestinationKind::Sequence)
            );
            let detail_text = fault.to_string();
            let hint = match &fault {
                Fault::Cancelled => None,
                _ => crate::recovery::fault_hint(crate::recovery::Command::Render, &fault)
                    .or_else(|| {
                        crate::recovery::text_hint(
                            crate::recovery::Command::Render,
                            &detail_text,
                        )
                    })
                    .or_else(|| {
                        resumable.then_some(
                            "lower --jobs or raise --gpu-budget/--memory-budget, then rerun with --resume",
                        )
                    }),
            };
            let cancelled = fault == Fault::Cancelled;
            let code = match cancelled {
                true => crate::Code::Cancelled,
                false => crate::recovery::fault_code(&fault),
            };
            Err(Error::failed(detail_text)
                .coded(code)
                .with_hint(hint)
                .with_notes(notes))
        }
    }
}

pub(crate) fn run_measured_with(request: &Request) -> Result<RenderRun, Fault> {
    let kind = classify(&request.output, request.lineage.is_some())?;
    let shape = match kind {
        DestinationKind::Sequence => grana_artifact::plan::Shape::Directory,
        DestinationKind::Image
        | DestinationKind::Figure
        | DestinationKind::Lineage
        | DestinationKind::Movie => grana_artifact::plan::Shape::File,
    };
    grana_artifact::plan::validate_target("render", &request.output, shape)
        .map_err(|error| Fault::external(error.to_string()))?;
    let extension = request
        .output
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let overview_extension = matches!(extension.as_deref(), Some("png" | "svg" | "pdf"));
    let auto_overview = !request.series_explicit
        && overview_extension
        && request.view.is_none()
        && request.lineage.is_none()
        && request.params.is_none()
        && request.write_params.is_none()
        && request.save_view.is_none()
        && !request.resume;
    let plate =
        if request.layout.is_some() || (auto_overview && !grana_image::is_remote(&request.input)) {
            crate::overview::plate_of_input(&request.input, request.spacing)?
        } else {
            None
        };
    if request.layout.is_some() || plate.is_some() {
        if request.shapes.is_some() || request.points.is_some() {
            return Err(Fault::external(
                "SpatialData element overlays apply to a single image render".to_string(),
            ));
        }
        return crate::overview::run(request, plate);
    }
    if request.resume && !matches!(kind, DestinationKind::Sequence | DestinationKind::Movie) {
        return Err(Fault::external(
            "--resume applies to a frame sequence folder or a movie file".to_string(),
        ));
    }
    if request.frame.is_some()
        && !matches!(
            kind,
            DestinationKind::Image | DestinationKind::Figure | DestinationKind::Lineage
        )
    {
        return Err(Fault::TimeStillOnly);
    }
    if request.lineage.is_some() && request.view.is_some() {
        return Err(Fault::LineageNoCamera);
    }
    if request.lineage.is_some() && request.transparent {
        return Err(Fault::LineageNoTransparency);
    }
    if request.lineage.is_some() && request.height.is_some() {
        return Err(Fault::LineageNoHeight);
    }
    if request.lineage.is_some() && request.save_view.is_some() {
        return Err(Fault::external(
            "a lineage page carries no camera to save as a named view".to_string(),
        ));
    }
    if request.save_view.is_some()
        && (grana_image::is_remote(&request.input)
            || !grana_project::is_project(Path::new(&request.input)))
    {
        return Err(Fault::external(
            "saving a named view needs a grana project input".to_string(),
        ));
    }
    if request.output.exists() && kind == DestinationKind::Sequence && !request.resume {
        return Err(Fault::SequenceFolderExists {
            path: request.output.display().to_string(),
        });
    }
    let mut params = match &request.params {
        Some(path) => {
            RenderParams::read(path).map_err(|error| Fault::external(error.to_string()))?
        }
        None => RenderParams::default(),
    };
    let convention = request.convention.or(params.convention).unwrap_or_default();
    params.convention = Some(convention);
    let cancel = grana_base::sync::Cancel::new();
    let opening = Instant::now();
    let mut workspace = crate::open::open_cancelled_selected(
        &request.input,
        request.series,
        request.group.as_deref(),
        &request.selection,
        request.spacing,
        request.time_pages,
        &cancel,
    )?;
    let opened = opening.elapsed();
    if request.await_identity {
        crate::open::await_identity_cancelled(&mut workspace, &request.input, &cancel)?;
        grana_image::clear_decode_cache();
    }
    if let Some(name) = request.view.as_deref() {
        if !workspace.views().iter().any(|view| view.name == name) {
            return Err(Fault::NoViewNamed {
                path: request.input.clone(),
                view: name.to_string(),
            });
        }
        workspace.apply_named_view(name)?;
    }
    params
        .apply_scene(&mut workspace)
        .map_err(|error| Fault::external(error.to_string()))?;
    if let Some(fault) = workspace.take_error() {
        return Err(fault);
    }
    crate::spatial_overlay::install(
        &mut workspace,
        request.shapes.as_deref(),
        request.points.as_deref(),
    )?;
    workspace
        .scene()
        .expect("the opened workspace holds a scene")
        .check_plugins()?;
    project(&mut workspace, request.projection)?;
    let frames = workspace
        .scene()
        .expect("the opened workspace holds a scene")
        .frame_count();
    let frame = request.frame.or(params.frame).unwrap_or_else(|| {
        workspace
            .scene()
            .expect("the opened workspace holds a scene")
            .time()
    });
    if frame >= frames {
        return Err(Fault::FrameOutside { frames, frame });
    }
    workspace.execute(Command::SetTime(frame));
    if let Some(fault) = workspace.take_error() {
        return Err(fault);
    }
    let saved_view = workspace.take_view();
    let mut params_write: Option<(PathBuf, String)> = None;
    let mut view_save: Option<(String, ViewState)> = None;
    let plan = if let Some(name) = &request.lineage {
        let scene = workspace
            .scene()
            .expect("the opened workspace holds a scene");
        let set = scene
            .objects
            .iter()
            .find(|set| set.name() == name || set.key().as_str() == name)
            .ok_or_else(|| Fault::NoObjectSetNamed {
                path: request.input.clone(),
                set: name.clone(),
            })?
            .id();
        let tracks = scene
            .objects
            .get(set)
            .and_then(|set| set.tracks())
            .ok_or_else(|| Fault::NoTrackedLineage { name: name.clone() })?;
        let width = request
            .width
            .or(params.width)
            .unwrap_or(grana_figure::annotate::lineage::DEFAULT_WIDTH);
        let page = grana_figure::annotate::lineage::page_size(tracks.set().len(), width)?;
        if grana_display::OutputSize::try_of(page[0], page[1]).is_none() {
            return Err(Fault::OutputSize {
                width: page[0],
                height: page[1],
            });
        }
        let size = OutputSize::of(page[0], page[1]);
        let camera = Camera::new(35.0);
        Plan::lineage(
            request.output.clone(),
            set,
            size,
            Pose {
                time: frame,
                camera: camera.state(),
                look: None,
            },
            scene.region,
        )
    } else {
        let mut camera = Camera::new(35.0);
        let mut timeline = workspace.timeline().clone();
        if let Some(view) = &saved_view {
            camera.restore(view.camera);
            timeline = view.timeline.clone();
        }
        let pyramid = workspace
            .scene()
            .expect("the opened workspace holds a scene")
            .dataset
            .pyramid();
        let single_plane = pyramid.level(0).extent().z() == 1;
        let default_slice = saved_view.is_none() && single_plane && params.slice.is_none();
        let plane_aspect = default_slice.then(|| {
            let frame = pyramid.slice_frame(2, convention);
            frame.half_width() / frame.half_height()
        });
        let width = request
            .width
            .or(params.width)
            .unwrap_or_else(|| default_width(&saved_view, kind));
        let even = kind == DestinationKind::Movie;
        let size = match request.height.or(params.height) {
            Some(height) => {
                OutputSize::try_of(width, height).ok_or(Fault::OutputSize { width, height })?
            }
            None => {
                if !(OutputSize::MIN..=OutputSize::MAX).contains(&width) {
                    return Err(Fault::OutputSize {
                        width,
                        height: OutputSize::MIN,
                    });
                }
                let height = match plane_aspect {
                    Some(aspect) => (f64::from(width) / f64::from(aspect)).round() as u32,
                    None => width * OutputSize::ASPECT[1] / OutputSize::ASPECT[0],
                };
                let height = height.clamp(OutputSize::MIN, OutputSize::MAX);
                OutputSize::of(width, height)
            }
        };
        let size = if even { size.even() } else { size };
        if saved_view.is_none() {
            if default_slice {
                let frame = pyramid.slice_frame(2, convention);
                let level = pyramid.level(0);
                camera.set_slice(grana_display::Slice::new(
                    2,
                    frame.right(),
                    frame.up(),
                    frame.step(),
                ));
                camera.fit_slice(
                    Vec3::from(level.slice_center(2, 0)),
                    frame.half_width(),
                    frame.half_height(),
                    aspect(size.to_array()),
                );
            } else if params
                .slice
                .as_ref()
                .is_none_or(|slice| slice.clear == Some(true))
            {
                camera
                    .fit(
                        workspace
                            .scene()
                            .expect("the opened workspace holds a scene")
                            .dataset
                            .world_size(),
                        aspect(size.to_array()),
                    )
                    .map_err(Fault::external)?;
            }
        }
        params
            .apply_camera(&workspace, &mut camera, aspect(size.to_array()))
            .map_err(|error| Fault::external(error.to_string()))?;
        let transparent = request.transparent
            || params.transparent.unwrap_or_else(|| {
                saved_view
                    .as_ref()
                    .is_some_and(|view| view.export.transparent)
            });
        if let Some(path) = &request.write_params {
            let effective = RenderParams::capture(
                &workspace,
                &camera,
                size.width(),
                size.height(),
                frame,
                transparent,
                convention,
            );
            let text = effective
                .to_toml()
                .map_err(|error| Fault::external(error.to_string()))?;
            params_write = Some((path.clone(), text));
        }
        if let Some(name) = &request.save_view {
            let mut export = workspace.export();
            match kind {
                DestinationKind::Movie => export.movie = size.width(),
                DestinationKind::Image | DestinationKind::Figure | DestinationKind::Sequence => {
                    export.image = size.width()
                }
                DestinationKind::Lineage => unreachable!("a lineage page saves no view"),
            }
            export.transparent = transparent;
            let view = ViewState {
                camera: camera.state(),
                timeline: timeline.clone(),
                export,
            };
            view_save = Some((name.clone(), view));
        }
        let scene = workspace
            .scene()
            .expect("the opened workspace holds a scene");
        Job {
            kind,
            output: &request.output,
            camera: &camera,
            timeline: &timeline,
            scene,
            size,
            frame,
            transparent,
            resume: request.resume,
            convention,
        }
        .plan()?
    };
    let image = workspace
        .image()
        .expect("the opened workspace holds an image");
    let params_digest = match &request.params {
        Some(path) => grana_file::sha256(path)
            .map(|digest| hex_digest(&digest))
            .unwrap_or_else(|_| "unreadable".to_string()),
        None => "default".to_string(),
    };
    let fingerprint = grana_artifact::plan::Fingerprint::new("render")
        .field("input", request.input.as_bytes())
        .field("series", request.series.to_string())
        .field(
            "spacing",
            request
                .spacing
                .map(|value| format!("{}:{}:{}", value.x(), value.y(), value.z()))
                .unwrap_or_default(),
        )
        .field("kind", kind.name())
        .field(
            "budget",
            request
                .budget
                .unwrap_or(grana_render::DEFAULT_BUDGET)
                .to_string(),
        )
        .field(
            "memory_budget",
            request.memory_budget.unwrap_or(0).to_string(),
        )
        .field("jobs", request.jobs.unwrap_or(0).to_string())
        .field("params", params_digest)
        .field("convention", convention.name())
        .field("plan", plan.fingerprint())
        .field(
            "scene",
            format!(
                "{:?}",
                workspace
                    .scene()
                    .expect("the opened workspace holds a scene")
                    .state()
            ),
        )
        .field("identity", image.identity().unwrap_or(0).to_string())
        .finish();
    let state = grana_artifact::plan::State::of("render", &request.output, &fingerprint);
    let size = plan.output_size();
    let mut resources = format!(
        "gpu {} MiB",
        request.budget.unwrap_or(grana_render::DEFAULT_BUDGET) >> 20
    );
    if let Some(memory) = request.memory_budget {
        resources.push_str(&format!(", memory {} MiB", memory >> 20));
    }
    if let Some(jobs) = request.jobs {
        resources.push_str(&format!(", jobs {jobs}"));
    }
    let mut preview =
        grana_artifact::plan::Plan::new("render", &request.output, fingerprint.clone(), state)
            .step(
                "open",
                format!("{} (series {})", request.input, request.series),
            )
            .step(
                "prepare",
                format!("{} {}x{}", kind.name(), size[0], size[1]),
            )
            .step(
                "render",
                format!(
                    "{} frame{}",
                    plan.frame_count(),
                    if plan.frame_count() == 1 { "" } else { "s" }
                ),
            )
            .step("resources", resources)
            .step(
                "write",
                format!("{} {}", kind.name(), request.output.display()),
            );
    if let Some((path, _)) = &params_write {
        preview = preview.step("params", format!("write {}", path.display()));
    }
    if let Some((name, _)) = &view_save {
        preview = preview.step("view", format!("save named view {name}"));
    }
    if request.dry_run {
        return Ok(RenderRun::Planned(preview));
    }
    if state == grana_artifact::plan::State::UpToDate {
        return Ok(RenderRun::UpToDate(preview));
    }
    if let Some(parent) = request.output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| Fault::Create {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    if let Some((path, text)) = params_write {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| Fault::Create {
                path: parent.display().to_string(),
                detail: error.to_string(),
            })?;
        }
        grana_file::write(&path, text.as_bytes()).map_err(|error| Fault::Write {
            path: path.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    if let Some((name, view)) = view_save {
        workspace
            .store_named_view(&name, view.clone())
            .map_err(|fault| Fault::external(fault.to_string()))?;
        crate::open::await_identity_cancelled(&mut workspace, &request.input, &cancel)?;
        crate::open::save_project_cancelled(
            &mut workspace,
            Path::new(&request.input),
            view,
            &cancel,
        )?;
    }
    let scene = workspace
        .scene()
        .expect("the opened workspace holds a scene");
    let channels = Arc::new(Channels::render(Arc::clone(&image), scene));
    let cache = grana_pipeline::surface::Cache::new(Arc::clone(&channels), scene)?;
    let surfaces = Arc::new(crate::surfaces::Traced::new(Arc::new(cache)))
        as Arc<dyn grana_offscreen::Surfaces>;
    let decode_before = image.decode();
    let starting = Instant::now();
    let budget = request.budget.unwrap_or(grana_render::DEFAULT_BUDGET);
    let task = Task {
        plan,
        scene: scene.snapshot().into_scene(),
        bricks: Arc::new(ImageBricks::new(channels)),
        surfaces,
        budget: request.budget,
        memory: request.memory_budget,
        jobs: request.jobs,
    };
    let workers = grana_offscreen::parallel_workers(
        &task.plan,
        scene.dataset.pyramid(),
        budget,
        request.memory_budget,
        request.jobs,
    );
    let mut started = starting.elapsed();
    let mut progress = crate::progress::Progress::new();
    let (
        outcome,
        rendered,
        passes,
        statistics,
        probe_hits,
        probe_misses,
        peak_gpu_bytes,
        budget_bytes,
        resumed_frames,
        timing,
        chunks,
    ) = if workers > 1 {
        let mut notify = |update: grana_offscreen::Update| match update {
            grana_offscreen::Update::Progress { frame, total } => {
                progress.update("rendering", frame as usize, total as usize);
            }
            grana_offscreen::Update::Chunk(grana_offscreen::ChunkEvent::Started { .. }) => {}
            grana_offscreen::Update::Chunk(grana_offscreen::ChunkEvent::Retry {
                index,
                attempt,
                detail,
                ..
            }) => {
                grana_base::alert!("warn render retry chunk {index} attempt {attempt}: {detail}");
            }
            grana_offscreen::Update::Chunk(grana_offscreen::ChunkEvent::Finished { .. }) => {}
        };
        let running = Instant::now();
        let parallel = grana_offscreen::run_parallel(task, budget, &cancel, &mut notify);
        let rendered = running.elapsed();
        (
            parallel.outcome,
            rendered,
            None,
            grana_render::Statistics::default(),
            0,
            0,
            parallel.peak_gpu_bytes,
            parallel.budget_bytes,
            parallel.resumed,
            parallel.timing,
            parallel.chunks.len(),
        )
    } else {
        let mut offline = Offline::headless_with_budget(budget)?;
        started = starting.elapsed();
        let mut render_progress = |frame: u32, total: u32| {
            progress.update("rendering", frame as usize, total as usize);
        };
        let running = Instant::now();
        let outcome = offline.run(task, &cancel, &mut render_progress);
        let rendered = running.elapsed();
        let passes = offline.passes();
        let statistics = offline.statistics();
        let timing = offline.timing();
        let (probe_hits, probe_misses) = offline.probe_cache();
        (
            outcome,
            rendered,
            passes,
            statistics,
            probe_hits,
            probe_misses,
            offline.peak_gpu_bytes(),
            offline.budget(),
            offline.resumed(),
            timing,
            timing.chunks,
        )
    };
    progress.finish();
    let decode_after = image.decode();
    let decode = match (decode_before, decode_after) {
        (Some(before), Some(after)) => {
            let decoded = after.decoded_bytes().saturating_sub(before.decoded_bytes());
            let requested = after
                .requested_bytes()
                .saturating_sub(before.requested_bytes());
            Some(DecodeMetrics {
                decoded_bytes: decoded,
                requested_bytes: requested,
                blocks: after.blocks().saturating_sub(before.blocks()),
                amplification: if requested > 0 {
                    decoded as f32 / requested as f32
                } else {
                    0.0
                },
                spent_ms: after.spent().saturating_sub(before.spent()) as f64 / 1.0e6,
                loading_ms: after.loading().saturating_sub(before.loading()) as f64 / 1.0e6,
            })
        }
        _ => None,
    };
    let metrics = RenderMetrics {
        open_ms: opened.as_secs_f64() * 1.0e3,
        start_ms: started.as_secs_f64() * 1.0e3,
        render_ms: rendered.as_secs_f64() * 1.0e3,
        decode,
        passes: passes.as_ref().map(|(profile, _)| *profile),
        statistics,
        probe_hits,
        probe_misses,
        peak_gpu_bytes,
        budget_bytes,
        resumed_frames,
        encode_ms: timing.encode_ms,
        write_ms: timing.write_ms,
        chunks,
    };
    if std::env::var_os("GRANA_TRACE").is_some() {
        eprintln!(
            "render open={:.1}ms start={:.1}ms render={:.1}ms encode={:.1}ms write={:.1}ms",
            metrics.open_ms,
            metrics.start_ms,
            metrics.render_ms,
            metrics.encode_ms,
            metrics.write_ms
        );
        if let Some(decode) = metrics.decode {
            eprintln!(
                "decode decoded={} requested={} blocks={} amplification={:.2} spent={:.1}ms loading={:.1}ms",
                decode.decoded_bytes,
                decode.requested_bytes,
                decode.blocks,
                decode.amplification,
                decode.spent_ms,
                decode.loading_ms
            );
        }
    }
    grana_base::info!(
        target: "crate::render",
        open = opened.as_secs_f64() * 1.0e3,
        start = started.as_secs_f64() * 1.0e3,
        render = rendered.as_secs_f64() * 1.0e3,
        encode = timing.encode_ms,
        write = timing.write_ms,
        chunks,
        workers,
        "the render reported its milestones"
    );
    if let Some(decode) = image.decode() {
        grana_base::info!(
            target: "crate::render",
            decoded = decode.decoded_bytes(),
            requested = decode.requested_bytes(),
            amplification = decode.amplification(),
            blocks = decode.blocks(),
            spent = decode.spent() as f64 / 1.0e6,
            loading = decode.loading() as f64 / 1.0e6,
            "the render reported the bytes it decoded"
        );
    }
    if let Some((passes, samples)) = passes {
        let detail = passes
            .sections()
            .map(|(pass, millis)| format!("{pass} {millis:.2}"))
            .collect::<Vec<_>>()
            .join(" ");
        grana_base::info!(
            target: "crate::render",
            samples,
            average = passes.total(),
            %detail,
            "the render attributed its passes"
        );
    }
    match outcome {
        Outcome::Complete { path } => Ok(RenderRun::Rendered {
            path,
            metrics: Box::new(metrics),
            fingerprint,
        }),
        Outcome::Picture { .. } => Err(Fault::InternalFault {
            subject: "the offline render".to_string(),
            detail: "a render task returned a bare picture".to_string(),
        }),
        Outcome::Failed { detail } => Err(detail),
        Outcome::Cancelled => Err(Fault::Cancelled),
    }
}

struct Job<'a> {
    kind: DestinationKind,
    output: &'a Path,
    camera: &'a Camera,
    timeline: &'a Timeline,
    scene: &'a Scene,
    size: OutputSize,
    frame: u32,
    transparent: bool,
    resume: bool,
    convention: Convention,
}

impl Job<'_> {
    fn plan(&self) -> Result<Plan, Fault> {
        let camera = self.camera.state();
        let region = self.scene.region;
        match self.kind {
            DestinationKind::Image => {
                if self.frame >= self.scene.frame_count() {
                    return Err(Fault::FrameOutside {
                        frames: self.scene.frame_count(),
                        frame: self.frame,
                    });
                }
                Ok(Plan::image(
                    self.output.to_path_buf(),
                    self.size,
                    self.transparent,
                    Pose {
                        time: self.frame,
                        camera,
                        look: None,
                    },
                    region,
                )
                .with_convention(self.convention))
            }
            DestinationKind::Figure => {
                if self.frame >= self.scene.frame_count() {
                    return Err(Fault::FrameOutside {
                        frames: self.scene.frame_count(),
                        frame: self.frame,
                    });
                }
                Ok(Plan::figure(
                    self.output.to_path_buf(),
                    self.size,
                    self.transparent,
                    Pose {
                        time: self.frame,
                        camera,
                        look: None,
                    },
                    region,
                )
                .with_convention(self.convention))
            }
            DestinationKind::Movie => {
                let poses =
                    grana_offscreen::movie_poses(self.timeline, self.scene.frame_count(), camera);
                if poses.is_empty() {
                    return Err(Fault::DatasetNoFrames);
                }
                let fingerprint = format!(
                    "{}|{}|{:?}|{:?}",
                    self.scene.dataset.name(),
                    self.scene.dataset.frame_count(),
                    self.scene.dataset.world_size(),
                    self.scene.state()
                );
                Ok(Plan::movie(
                    self.output.to_path_buf(),
                    self.size,
                    self.transparent,
                    poses,
                    self.timeline.fps(),
                    region,
                )
                .with_resume(self.resume)
                .with_convention(self.convention)
                .with_fingerprint(fingerprint))
            }
            DestinationKind::Sequence => {
                let frames = self.scene.frame_count();
                if frames == 0 {
                    return Err(Fault::DatasetNoFrames);
                }
                let poses = grana_offscreen::frame_poses(frames, camera);
                let fingerprint = format!(
                    "{}|{}|{:?}|{:?}",
                    self.scene.dataset.name(),
                    self.scene.dataset.frame_count(),
                    self.scene.dataset.world_size(),
                    self.scene.state()
                );
                Ok(Plan::sequence(
                    self.output.to_path_buf(),
                    crate::app::workspace::slug(self.scene.dataset.name()),
                    self.size,
                    self.transparent,
                    poses,
                    region,
                )
                .with_resume(self.resume)
                .with_convention(self.convention)
                .with_fingerprint(fingerprint))
            }
            DestinationKind::Lineage => {
                unreachable!("a lineage page is planned before the camera fits")
            }
        }
    }
}

fn classify(output: &Path, lineage: bool) -> Result<DestinationKind, Fault> {
    let extension = output
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    if lineage {
        return match extension.as_deref() {
            Some("svg" | "pdf") => Ok(DestinationKind::Lineage),
            _ => Err(Fault::LineagePageFormat),
        };
    }
    if output.is_dir() {
        return Ok(DestinationKind::Sequence);
    }
    match extension.as_deref() {
        Some("png" | "tif" | "tiff") => Ok(DestinationKind::Image),
        Some("svg" | "pdf") => Ok(DestinationKind::Figure),
        Some("mp4" | "mov") => Ok(DestinationKind::Movie),
        None => Ok(DestinationKind::Sequence),
        Some(other) => Err(Fault::RenderFormat {
            extension: other.to_string(),
        }),
    }
}

fn project(workspace: &mut Workspace, projection: Option<Projection>) -> Result<(), Fault> {
    let Some(projection) = projection else {
        return Ok(());
    };
    let channels = workspace.scene().map_or(0, |scene| scene.channels.len());
    for channel in 0..channels {
        workspace.execute(Command::SetChannelProjection {
            channel,
            projection,
        });
    }
    match workspace.take_error() {
        Some(fault) => Err(fault),
        None => Ok(()),
    }
}

fn default_width(view: &Option<ViewState>, kind: DestinationKind) -> u32 {
    view.as_ref().map_or(OutputSize::DEFAULT_WIDTH, |view| {
        let width = match kind {
            DestinationKind::Movie => view.export.movie,
            DestinationKind::Image
            | DestinationKind::Figure
            | DestinationKind::Sequence
            | DestinationKind::Lineage => view.export.image,
        };
        if width == 0 {
            OutputSize::DEFAULT_WIDTH
        } else {
            width
        }
    })
}

fn aspect(size: [u32; 2]) -> f32 {
    size[0].max(1) as f32 / size[1].max(1) as f32
}

fn recovery_notes(request: &Request) -> Vec<String> {
    let recovery = match classify(&request.output, request.lineage.is_some()) {
        Ok(DestinationKind::Movie) => grana_video::diagnose_movie(&request.output),
        Ok(DestinationKind::Sequence) => grana_video::diagnose_sequence(&request.output),
        _ => None,
    };
    let Some(recovery) = recovery else {
        return Vec::new();
    };
    vec![
        format!(
            "recovery saved={} total={} damaged={} orphan={} stale={} checkpoint={}",
            recovery.saved(),
            recovery.total(),
            recovery.damaged_label(),
            recovery.orphans(),
            recovery.stale(),
            recovery.checkpoint().display()
        ),
        format!("resume {}", resume_command()),
    ]
}

pub(crate) fn resume_command() -> String {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let mut parts = vec!["grana".to_string()];
    parts.extend(args.iter().map(|argument| quote_argument(argument)));
    if !args.iter().any(|argument| argument == "--resume") {
        parts.push("--resume".to_string());
    }
    parts.join(" ")
}

fn quote_argument(argument: &str) -> String {
    if argument.is_empty()
        || argument
            .chars()
            .any(|character| character.is_whitespace() || character == '"')
    {
        format!("\"{}\"", argument.replace('"', "\\\""))
    } else {
        argument.to_string()
    }
}
