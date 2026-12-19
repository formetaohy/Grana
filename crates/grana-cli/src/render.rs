use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use grana_animation::Timeline;
use grana_display::{Camera, OutputSize};
use grana_offline::{Offline, Outcome, Plan, Pose, Task};
use grana_pipeline::Channels;
use grana_project::ViewState;
use grana_scene::Scene;
use grana_session::{Command, Kind as MessageKind, Session, Transfer};
use grana_volume::Projection;
use serde::Serialize;

use crate::Error;
use crate::bricks::ImageBricks;
use crate::command::RenderArgs;
use crate::output::Reply;
use grana_i18n::Fault;

const OPEN_LIMIT: Duration = Duration::from_secs(600);
const OPEN_POLL: Duration = Duration::from_millis(10);

pub(crate) struct Request {
    pub input: PathBuf,
    pub output: PathBuf,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame: Option<u32>,
    pub view: Option<String>,
    pub lineage: Option<String>,
    pub transparent: bool,
    pub projection: Option<Projection>,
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

pub(crate) struct Rendered {
    pub path: PathBuf,
    pub kind: &'static str,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize)]
struct RenderResult {
    output: String,
    kind: &'static str,
    width: u32,
    height: u32,
}

pub(crate) fn command(arguments: RenderArgs) -> Result<Reply, Error> {
    let request = Request {
        input: arguments.input,
        output: arguments.output,
        width: arguments.width,
        height: arguments.height,
        frame: arguments.frame,
        view: arguments.view,
        lineage: arguments.lineage,
        transparent: arguments.transparent,
        projection: arguments.projection.map(|value| value.projection()),
    };
    match run(&request) {
        Ok(rendered) => {
            grana_log::info!(target: "grana::render", output = %rendered.path.display(), "the render finished");
            let output = rendered.path.display().to_string();
            let text = format!("{output}\n");
            Reply::new(
                text,
                RenderResult {
                    output,
                    kind: rendered.kind,
                    width: rendered.width,
                    height: rendered.height,
                },
            )
        }
        Err(fault) => {
            grana_log::error!(target: "grana::render", detail = %fault, "the render failed");
            Err(Error::failed(fault.to_string()))
        }
    }
}

pub(crate) fn run(request: &Request) -> Result<Rendered, Fault> {
    let kind = classify(&request.output, request.lineage.is_some())?;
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
    if request.output.exists() && kind == DestinationKind::Sequence {
        return Err(Fault::SequenceFolderExists {
            path: request.output.display().to_string(),
        });
    }
    if let Some(parent) = request.output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| Fault::Create {
            path: parent.display().to_string(),
            detail: error.to_string(),
        })?;
    }
    let opening = Instant::now();
    let mut session = open(&request.input)?;
    let opened = opening.elapsed();
    project(&mut session, request.projection);
    let view = named(&mut session, request.view.as_deref(), &request.input)?;
    let scene = session.scene().expect("the opened session holds a scene");
    let image = session.image().expect("the opened session holds an image");
    let (plan, size) = if let Some(name) = &request.lineage {
        let set = scene
            .objects
            .iter()
            .find(|set| set.name() == name)
            .ok_or_else(|| Fault::NoObjectSetNamed {
                path: request.input.display().to_string(),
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
            .unwrap_or(grana_figure::lineage::DEFAULT_WIDTH);
        let page = grana_figure::lineage::page_size(tracks.set().len(), width)?;
        if grana_display::OutputSize::try_of(page[0], page[1]).is_none() {
            return Err(Fault::OutputSize {
                width: page[0],
                height: page[1],
            });
        }
        let size = OutputSize::of(page[0], page[1]);
        let time = request.frame.unwrap_or_else(|| scene.time());
        if time >= scene.frame_count() {
            return Err(Fault::FrameOutside {
                frames: scene.frame_count(),
                frame: time,
            });
        }
        let camera = Camera::new(35.0);
        (
            Plan::lineage(
                request.output.clone(),
                set,
                size,
                Pose {
                    time,
                    camera: camera.state(),
                    look: None,
                },
                scene.region,
            ),
            size,
        )
    } else {
        let mut camera = Camera::new(35.0);
        let mut timeline = session.timeline().clone();
        if let Some(view) = &view {
            camera.restore(view.camera);
            timeline = view.timeline.clone();
        }
        let width = request.width.unwrap_or_else(|| default_width(&view, kind));
        let even = kind == DestinationKind::Movie;
        let size = match request.height {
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
                let height = ((u64::from(width) * u64::from(OutputSize::ASPECT[1])
                    / u64::from(OutputSize::ASPECT[0])) as u32)
                    .clamp(OutputSize::MIN, OutputSize::MAX);
                OutputSize::of(width, height)
            }
        };
        let size = if even { size.even() } else { size };
        if view.is_none() {
            camera.fit(scene.dataset.world_size(), aspect(size.to_array()));
        }
        let plan = Job {
            kind,
            output: &request.output,
            camera: &camera,
            timeline: &timeline,
            scene,
            request,
            size,
        }
        .plan()?;
        (plan, size)
    };
    let surfaces = match session.surface_cache() {
        Some(cache) => {
            Arc::new(crate::surfaces::Traced::new(cache)) as Arc<dyn grana_offline::Surfaces>
        }
        None => {
            return Err(Fault::ChannelsOpening {
                path: request.input.display().to_string(),
            });
        }
    };
    let channels = Channels::render(Arc::clone(&image), scene);
    let starting = Instant::now();
    let mut offline = Offline::headless()?;
    let started = starting.elapsed();
    let task = Task {
        plan,
        scene: scene.snapshot().into_scene(),
        bricks: Arc::new(ImageBricks::new(Arc::new(channels))),
        surfaces,
        language: grana_i18n::Language::English,
    };
    let cancel = grana_sync::Cancel::new();
    let mut shown = u32::MAX;
    let mut progress = |frame: u32, total: u32| {
        if total > 1 && frame != shown {
            shown = frame;
            grana_log::progress!("\rrendered {frame} of {total}");
        }
    };
    let running = Instant::now();
    let outcome = offline.run(task, &cancel, &mut progress);
    let rendered = running.elapsed();
    if shown != u32::MAX {
        grana_log::alert!("");
    }
    let passes = offline.passes();
    grana_log::info!(
        target: "grana::render",
        open = opened.as_secs_f64() * 1.0e3,
        start = started.as_secs_f64() * 1.0e3,
        render = rendered.as_secs_f64() * 1.0e3,
        "the render reported its milestones"
    );
    if let Some(decode) = image.decode() {
        grana_log::info!(
            target: "grana::render",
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
        grana_log::info!(
            target: "grana::render",
            samples,
            average = passes.total(),
            %detail,
            "the render attributed its passes"
        );
    }
    match outcome {
        Outcome::Complete { path } => Ok(Rendered {
            path,
            kind: kind.name(),
            width: size.width(),
            height: size.height(),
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
    request: &'a Request,
    size: OutputSize,
}

impl Job<'_> {
    fn plan(&self) -> Result<Plan, Fault> {
        let camera = self.camera.state();
        let region = self.scene.region;
        match self.kind {
            DestinationKind::Image => {
                let frames = self.scene.frame_count();
                let time = self.request.frame.unwrap_or(self.scene.time());
                if time >= frames {
                    return Err(Fault::FrameOutside {
                        frames,
                        frame: time,
                    });
                }
                Ok(Plan::image(
                    self.output.to_path_buf(),
                    self.size,
                    self.request.transparent,
                    Pose {
                        time,
                        camera,
                        look: None,
                    },
                    region,
                ))
            }
            DestinationKind::Figure => {
                let frames = self.scene.frame_count();
                let time = self.request.frame.unwrap_or(self.scene.time());
                if time >= frames {
                    return Err(Fault::FrameOutside {
                        frames,
                        frame: time,
                    });
                }
                Ok(Plan::figure(
                    self.output.to_path_buf(),
                    self.size,
                    self.request.transparent,
                    Pose {
                        time,
                        camera,
                        look: None,
                    },
                    region,
                ))
            }
            DestinationKind::Movie => {
                let poses =
                    grana_offline::movie_poses(self.timeline, self.scene.frame_count(), camera);
                if poses.is_empty() {
                    return Err(Fault::DatasetNoFrames);
                }
                Ok(Plan::movie(
                    self.output.to_path_buf(),
                    self.size,
                    self.request.transparent,
                    poses,
                    self.timeline.fps(),
                    region,
                ))
            }
            DestinationKind::Sequence => {
                let frames = self.scene.frame_count();
                if frames == 0 {
                    return Err(Fault::DatasetNoFrames);
                }
                let poses = grana_offline::frame_poses(frames, camera);
                Ok(Plan::sequence(
                    self.output.to_path_buf(),
                    grana_session::slug(self.scene.dataset.name()),
                    self.size,
                    self.request.transparent,
                    poses,
                    region,
                ))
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

fn open(input: &Path) -> Result<Session, Fault> {
    if !input.exists() {
        return Err(Fault::InputMissing {
            path: input.display().to_string(),
        });
    }
    let language = grana_i18n::Language::English;
    let mut session = Session::new();
    if !matches!(session.open_path(input.to_path_buf()), Transfer::Started) {
        return Err(match session.message() {
            Some(message) => Fault::external(message.text(language)),
            None => Fault::CouldNotOpen {
                path: input.display().to_string(),
            },
        });
    }
    let start = Instant::now();
    loop {
        session.poll();
        if session.scene().is_some() {
            return Ok(session);
        }
        if let Some(message) = session.message()
            && message.kind() == MessageKind::Error
        {
            return Err(Fault::external(message.text(language)));
        }
        if start.elapsed() >= OPEN_LIMIT {
            return Err(Fault::OpenTimeout {
                path: input.display().to_string(),
                seconds: OPEN_LIMIT.as_secs(),
            });
        }
        std::thread::sleep(OPEN_POLL);
    }
}

fn project(session: &mut Session, projection: Option<Projection>) {
    let Some(projection) = projection else {
        return;
    };
    let channels = session.scene().map_or(0, |scene| scene.channels.len());
    for channel in 0..channels {
        session.execute(Command::SetChannelProjection {
            channel,
            projection,
        });
    }
}

fn named(
    session: &mut Session,
    name: Option<&str>,
    input: &Path,
) -> Result<Option<ViewState>, Fault> {
    match name {
        Some(name) => session
            .views()
            .iter()
            .find(|view| view.name == name)
            .map(|view| view.view.clone())
            .ok_or_else(|| Fault::NoViewNamed {
                path: input.display().to_string(),
                view: name.to_string(),
            })
            .map(Some),
        None => Ok(session.take_view()),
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
