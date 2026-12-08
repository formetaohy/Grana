use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grana_display::Camera;
use grana_engine::{Engine, View};
use grana_gpu::Headless;
use grana_session::{Command, Session, Transfer};
use grana_volume::Projection;
use serde::Deserialize;

use crate::cli::language;

const STEP_LIMIT: Duration = Duration::from_secs(240);
const IDLE_POLL: Duration = Duration::from_millis(1);
const OPEN_LIMIT: Duration = Duration::from_secs(600);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    output: PathBuf,
    width: u32,
    height: u32,
    budget: Option<u64>,
    timeout: Option<u64>,
    delivery: Option<String>,
    samples: Option<u32>,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    name: Option<String>,
    image: Option<String>,
    fit: Option<bool>,
    orbit: Option<[f32; 2]>,
    pan: Option<[f32; 2]>,
    zoom: Option<f32>,
    seek: Option<u32>,
    projection: Option<String>,
    keyframe: Option<f32>,
    film: Option<f32>,
    clip: Option<[f32; 4]>,
    width: Option<u32>,
    height: Option<u32>,
    audit: Option<bool>,
}

struct Row {
    name: String,
    time: u32,
    iterations: u32,
    seconds: f64,
    level: usize,
    visible: usize,
    demand: usize,
    resident: usize,
    capacity: usize,
    truncated: bool,
    starved: bool,
    presentable: bool,
    frozen: u32,
    idle_iterations: u32,
    idle_submissions: u64,
    image: String,
    accumulated: u32,
    residual: Option<f32>,
    refinement: String,
    audit_pixels: Option<u32>,
    audit_delta: Option<u8>,
}

pub fn run(input: &Path, script: &Path) -> Result<PathBuf, String> {
    let script = read(script)?;
    if script.width == 0 || script.height == 0 {
        return Err("a session script sizes its viewport to at least one pixel".to_string());
    }
    if script.steps.is_empty() {
        return Err("a session script holds at least one step".to_string());
    }
    std::fs::create_dir_all(&script.output).map_err(|error| {
        format!(
            "failed to create the folder {}: {error}",
            script.output.display()
        )
    })?;
    if !input.exists() {
        return Err(format!("{} does not exist", input.display()));
    }
    let mut session = open(input)?;
    let headless = Headless::shared()?;
    let budget = script
        .budget
        .map(|budget| budget << 20)
        .unwrap_or_else(|| grana_render::texture_budget(headless.memory()));
    let mut engine = Engine::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.ledger(),
        budget,
        headless.pipelines(),
    );
    let size = [script.width, script.height];
    let limit = script
        .timeout
        .map(Duration::from_secs)
        .unwrap_or(STEP_LIMIT);
    let samples = match script.delivery.as_deref() {
        None | Some("interactive") => {
            if script.samples.is_some() {
                return Err(
                    "a session script only counts samples under capture delivery".to_string(),
                );
            }
            None
        }
        Some("capture") => Some(script.samples.unwrap_or(0)),
        Some(other) => {
            return Err(format!(
                "a session script drives either `interactive` or `capture` delivery, not `{other}`"
            ));
        }
    };
    let mut driver = Driver {
        engine: &mut engine,
        headless: &headless,
        session: &mut session,
        camera: Camera::new(35.0),
        size,
        budget,
        samples,
        limit,
        output: &script.output,
    };
    let mut rows = Vec::with_capacity(script.steps.len());
    for (index, step) in script.steps.iter().enumerate() {
        rows.push(driver.drive(step, index)?);
    }
    let path = script.output.join("report.toml");
    write_report(&path, &rows)?;
    Ok(path)
}

fn read(path: &Path) -> Result<Script, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("failed to parse {}: {error}", path.display()))
}

fn open(input: &Path) -> Result<Session, String> {
    let mut session = Session::new();
    if !matches!(session.open_path(input.to_path_buf()), Transfer::Started) {
        return Err(match session.message() {
            Some(message) => message.text(language()),
            None => format!("{} could not be opened", input.display()),
        });
    }
    let start = Instant::now();
    loop {
        session.poll();
        if session.scene().is_some() {
            return Ok(session);
        }
        if let Some(message) = session.message()
            && message.kind() == grana_session::Kind::Error
        {
            return Err(message.text(language()));
        }
        if start.elapsed() >= OPEN_LIMIT {
            return Err(format!(
                "{} did not open within {} seconds",
                input.display(),
                OPEN_LIMIT.as_secs()
            ));
        }
        std::thread::sleep(IDLE_POLL);
    }
}

fn apply(
    session: &mut Session,
    camera: &mut Camera,
    step: &Step,
    size: [u32; 2],
) -> Result<(), String> {
    if let Some(projection) = step.projection.as_deref() {
        let projection = crate::projection(projection).ok_or_else(|| {
            format!("`{projection}` names no projection; use maximum, blend or shading")
        })?;
        set_projection(session, projection);
    }
    if let Some(time) = step.seek {
        let frames = session.scene().map_or(0, |scene| scene.frame_count());
        if time >= frames {
            return Err(format!(
                "frame {time} lies outside the dataset's {frames} frames"
            ));
        }
        session.execute(Command::SetTime(time));
    }
    let aspect = size[0] as f32 / size[1] as f32;
    if step.fit == Some(true)
        && let Some(world) = session.scene().map(|scene| scene.dataset.world_size())
    {
        camera.fit(world, aspect);
    }
    if let Some(delta) = step.orbit {
        camera.orbit(glam::Vec2::from(delta));
    }
    if let Some(delta) = step.pan {
        camera.pan(glam::Vec2::from(delta), size[1] as f32);
    }
    if let Some(scroll) = step.zoom {
        camera.zoom(scroll);
    }
    if let Some(plane) = step.clip {
        let (normal, offset) = ([plane[0], plane[1], plane[2]], plane[3]);
        let clip = grana_volume::Clip::restore(normal, offset)
            .ok_or_else(|| "a session step clips along a finite plane".to_string())?;
        session.execute(Command::SetClip(clip));
    }
    if let Some(at) = step.film {
        let duration = session.timeline().duration();
        if !at.is_finite() || at < 0.0 || at > duration {
            return Err(format!(
                "a film position lies on the timeline's {duration:.1} seconds, not {at}"
            ));
        }
        let Some(sample) = session.timeline().sample(at) else {
            return Err("the timeline holds no keyframe to film".to_string());
        };
        camera.restore(sample.camera);
        if sample.time != session.scene().map_or(0, |scene| scene.time()) {
            let frames = session.scene().map_or(0, |scene| scene.frame_count());
            if sample.time >= frames {
                return Err(format!(
                    "frame {} lies outside the dataset's {frames} frames",
                    sample.time
                ));
            }
            session.execute(Command::SetTime(sample.time));
        }
    }
    if let Some(at) = step.keyframe {
        let duration = session.timeline().duration();
        if !at.is_finite() || at < 0.0 || at > duration {
            return Err(format!(
                "a keyframe position lies on the timeline's {duration:.1} seconds, not {at}"
            ));
        }
        let time = session.scene().map_or(0, |scene| scene.time());
        session.insert_keyframe(grana_animation::Keyframe {
            at,
            time,
            camera: camera.state(),
        });
    }
    Ok(())
}

fn set_projection(session: &mut Session, projection: Projection) {
    let channels = session.scene().map_or(0, |scene| scene.channels.len());
    for channel in 0..channels {
        session.execute(Command::SetChannelProjection {
            channel,
            projection,
        });
    }
}

struct Driver<'a> {
    engine: &'a mut Engine,
    headless: &'a Headless,
    session: &'a mut Session,
    camera: Camera,
    size: [u32; 2],
    budget: u64,
    samples: Option<u32>,
    limit: Duration,
    output: &'a Path,
}

impl Driver<'_> {
    fn drive(&mut self, step: &Step, index: usize) -> Result<Row, String> {
        let size = [
            step.width.unwrap_or(self.size[0]),
            step.height.unwrap_or(self.size[1]),
        ];
        if size[0] == 0 || size[1] == 0 {
            return Err("a session step sizes its viewport to at least one pixel".to_string());
        }
        apply(self.session, &mut self.camera, step, size)?;
        let started = Instant::now();
        let mut iterations = 0u32;
        let mut info = grana_render::FrameInfo::default();
        let mut drawn = false;
        let mut idle_iterations = 0u32;
        let mut idle_submissions = 0u64;
        const IDLE_PROOF: u32 = 12;
        loop {
            self.session.poll();
            exchange(self.engine, self.session);
            let mut submitted = 0u64;
            if let Some(scene) = self.session.scene() {
                if !self.engine.holds(scene.dataset.pyramid()) {
                    let demand = grana_engine::demand(scene);
                    self.engine.set_dataset(
                        &self.headless.device,
                        scene.dataset.pyramid(),
                        self.budget,
                        size,
                        demand,
                    )?;
                }
                let overlays = grana_engine::overlays(scene);
                let delivery = match self.samples {
                    Some(0) => grana_render::Delivery::captured(None),
                    Some(samples) => grana_render::Delivery::exact(
                        NonZeroU32::new(samples)
                            .expect("a session script counts at least one sample per capture"),
                    ),
                    None => grana_render::Delivery::IMMEDIATE,
                };
                self.engine.draw(
                    &self.headless.device,
                    &self.headless.queue,
                    View {
                        scene,
                        camera: &self.camera,
                        size,
                        delivery,
                        overlays: &overlays,
                    },
                )?;
                iterations += 1;
                info = self.engine.info();
                submitted = info.submissions;
                drawn = true;
            }
            if converged(self.session, self.engine, info, drawn) {
                if self.samples.is_none() {
                    idle_iterations += 1;
                    idle_submissions += submitted;
                    if idle_iterations >= IDLE_PROOF {
                        break;
                    }
                } else {
                    break;
                }
            } else if started.elapsed() >= self.limit {
                return Err(format!(
                    "step {} never converged within {} seconds: level {}, {} of {} bricks resident, truncated {}, presentable {}, working {}, retrying {}, surfaces {}, requests {}, prefetch {}, drawn {}, accumulated {}, refined {}",
                    index + 1,
                    self.limit.as_secs(),
                    info.view.level,
                    info.view.resident,
                    info.view.demand,
                    info.truncated,
                    info.presentable(),
                    self.session.working(),
                    self.session.retrying(),
                    self.session.surfaces_settled(),
                    self.engine.requests_pending(),
                    self.engine.prefetch_pending(),
                    drawn,
                    info.accumulated,
                    info.refined(),
                ));
            }
            std::thread::sleep(IDLE_POLL);
        }
        let (pixels, image_size) = self
            .engine
            .read_image(&self.headless.device, &self.headless.queue)?;
        let stem = step
            .image
            .clone()
            .unwrap_or_else(|| format!("{:02}", index + 1));
        let (audit_pixels, audit_delta) = match step.audit {
            Some(true) => {
                if self.samples.is_none() {
                    return Err(
                        "a session step audits a capture convergence, not interactive playback"
                            .to_string(),
                    );
                }
                let reference = self.audit(size)?;
                let mut differing = 0u32;
                let mut delta = 0u8;
                let (lefts, _) = pixels.as_chunks::<4>();
                let (rights, _) = reference.as_chunks::<4>();
                for (left, right) in lefts.iter().zip(rights.iter()) {
                    let gap = left
                        .iter()
                        .zip(right.iter())
                        .take(3)
                        .map(|(a, b)| a.abs_diff(*b))
                        .max()
                        .unwrap_or(0);
                    if gap > 0 {
                        differing += 1;
                        delta = delta.max(gap);
                    }
                }
                (Some(differing), Some(delta))
            }
            Some(false) | None => (None, None),
        };
        let raster = grana_raster::Raster::new(image_size[0], image_size[1], pixels);
        let image = format!("{stem}.png");
        let path = self.output.join(&image);
        grana_raster::write(&path, &raster)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        let time = self.session.scene().map_or(0, |scene| scene.time());
        let (residual, refinement) = match info.refinement {
            grana_render::Refinement::Refining { residual, .. } => {
                (Some(residual), "refining".to_string())
            }
            grana_render::Refinement::Converged { residual } => {
                (Some(residual), "converged".to_string())
            }
            grana_render::Refinement::Spent { residual } => (Some(residual), "spent".to_string()),
        };
        Ok(Row {
            name: step.name.clone().unwrap_or(stem),
            time,
            iterations,
            seconds: started.elapsed().as_secs_f64(),
            level: info.view.level,
            visible: info.view.visible,
            demand: info.view.demand,
            resident: info.view.resident,
            capacity: info.view.capacity,
            truncated: info.truncated,
            starved: info.starved,
            presentable: info.presentable(),
            frozen: info.frozen,
            idle_iterations,
            idle_submissions,
            image,
            accumulated: info.accumulated,
            residual,
            refinement,
            audit_pixels,
            audit_delta,
        })
    }

    fn audit(&mut self, size: [u32; 2]) -> Result<Vec<u8>, String> {
        self.engine.restart_capture();
        let depth = self
            .samples
            .and_then(NonZeroU32::new)
            .map_or(8192, |samples| samples.get().saturating_mul(2).max(8192));
        let reference = grana_render::Delivery::exact(
            NonZeroU32::new(depth).expect("an audit deepens the sample count"),
        );
        let mut iterations = 0u32;
        loop {
            self.session.poll();
            exchange(self.engine, self.session);
            if let Some(scene) = self.session.scene() {
                let overlays = grana_engine::overlays(scene);
                self.engine.draw(
                    &self.headless.device,
                    &self.headless.queue,
                    View {
                        scene,
                        camera: &self.camera,
                        size,
                        delivery: reference,
                        overlays: &overlays,
                    },
                )?;
                iterations += 1;
                let info = self.engine.info();
                if info.accumulated >= reference.budget()
                    && converged_presentable(self.session, self.engine, info)
                {
                    break;
                }
            }
            if iterations > 100000 {
                return Err("an audit never reaches its reference depth".to_string());
            }
            std::thread::sleep(IDLE_POLL);
        }
        let (pixels, _) = self
            .engine
            .read_image(&self.headless.device, &self.headless.queue)?;
        Ok(pixels)
    }
}

fn converged_presentable(
    session: &Session,
    engine: &Engine,
    info: grana_render::FrameInfo,
) -> bool {
    session.scene().is_some()
        && !session.working()
        && !session.retrying()
        && session.surfaces_settled()
        && !engine.requests_pending()
        && !engine.prefetch_pending()
        && info.composed
        && !info.truncated
}

fn converged(
    session: &Session,
    engine: &Engine,
    info: grana_render::FrameInfo,
    drawn: bool,
) -> bool {
    drawn
        && session.scene().is_some()
        && !session.working()
        && !session.retrying()
        && session.surfaces_settled()
        && !engine.requests_pending()
        && !engine.prefetch_pending()
        && info.presentable()
        && !info.truncated
}

fn exchange(engine: &mut Engine, session: &mut Session) {
    let damages = session.take_damage();
    if !damages.is_empty() {
        engine.damage(&damages);
    }
    let bricks = session.take_bricks();
    if !bricks.is_empty() {
        engine.upload(&bricks);
    }
    let abandoned = session.take_abandoned();
    if !abandoned.is_empty() {
        engine.abandon(&abandoned);
    }
    let retries = session.take_retries();
    if !retries.is_empty() {
        engine.retry(&retries);
    }
    let time = session.scene().map_or(0, |scene| scene.time());
    if let Some(requests) =
        engine.poll_requests(session.pending_requests(), session.held_requests())
    {
        let current = session
            .scene()
            .is_some_and(|scene| scene.time() == requests.time);
        session.request(grana_session::Stream {
            time,
            wanted: &requests.wanted,
            volume: match current {
                true => requests.volume.as_slice(),
                false => &[],
            },
            prefetch: &requests.prefetch,
        });
    }
}

fn write_report(path: &Path, rows: &[Row]) -> Result<(), String> {
    let mut text = String::new();
    for row in rows {
        text.push_str("[[step]]\n");
        text.push_str(&format!("name = \"{}\"\n", row.name));
        text.push_str(&format!("time = {}\n", row.time));
        text.push_str(&format!("iterations = {}\n", row.iterations));
        text.push_str(&format!("seconds = {:.3}\n", row.seconds));
        text.push_str(&format!("level = {}\n", row.level));
        text.push_str(&format!("visible = {}\n", row.visible));
        text.push_str(&format!("demand = {}\n", row.demand));
        text.push_str(&format!("resident = {}\n", row.resident));
        text.push_str(&format!("capacity = {}\n", row.capacity));
        text.push_str(&format!("truncated = {}\n", row.truncated));
        text.push_str(&format!("starved = {}\n", row.starved));
        text.push_str(&format!("presentable = {}\n", row.presentable));
        text.push_str(&format!("frozen = {}\n", row.frozen));
        text.push_str(&format!("idle_iterations = {}\n", row.idle_iterations));
        text.push_str(&format!("idle_submissions = {}\n", row.idle_submissions));
        text.push_str(&format!("accumulated = {}\n", row.accumulated));
        text.push_str(&format!("refinement = \"{}\"\n", row.refinement));
        if let Some(residual) = row.residual {
            text.push_str(&format!("residual = {residual:.4}\n"));
        }
        if let Some(pixels) = row.audit_pixels {
            text.push_str(&format!("audit_pixels = {pixels}\n"));
        }
        if let Some(delta) = row.audit_delta {
            text.push_str(&format!("audit_delta = {delta}\n"));
        }
        text.push_str(&format!("image = \"{}\"\n", row.image));
    }
    std::fs::write(path, text)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}
