use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grana_display::Camera;
use grana_engine::{Engine, View};
use grana_event::{Control as Input, Stage, Stream};
use grana_gpu::Headless;
use grana_session::{Command, Session};
use grana_volume::{Convention, DisplayOrientation, ORIENTATION_KEY, Projection, ViewKind};
use serde::Deserialize;

const STEP_LIMIT: Duration = Duration::from_secs(240);
const IDLE_POLL: Duration = Duration::from_millis(1);
const CHECKPOINT: &str = ".grana-session-checkpoint";

fn checkpoint_directory(output: &Path) -> PathBuf {
    output.join(CHECKPOINT)
}

pub(crate) fn recovery_notes(script_path: &Path) -> Vec<String> {
    let Ok(script) = read(script_path) else {
        return Vec::new();
    };
    let directory = checkpoint_directory(&script.output);
    let Some(report) = grana_checkpoint::diagnose(&directory, &script.output) else {
        return Vec::new();
    };
    vec![
        format!(
            "recovery session saved {} of {} damaged {} orphan {} stale {} checkpoint {}",
            report.saved(),
            script.steps.len(),
            report.damaged(),
            report.orphans(),
            report.stale(),
            directory.display()
        ),
        format!("recovery resume {}", crate::render::resume_command()),
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Script {
    output: PathBuf,
    width: u32,
    height: u32,
    budget: Option<u64>,
    memory_budget: Option<u64>,
    jobs: Option<usize>,
    timeout: Option<u64>,
    delivery: Option<String>,
    samples: Option<u32>,
    convention: Option<String>,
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
    opacity: Option<f32>,
    keyframe: Option<f32>,
    film: Option<f32>,
    clip: Option<[f32; 4]>,
    slice: Option<usize>,
    slice_depth: Option<f32>,
    width: Option<u32>,
    height: Option<u32>,
    level: Option<usize>,
    audit: Option<bool>,
    reference: Option<String>,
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
    idle_iterations: u32,
    idle_submissions: u64,
    image: String,
    accumulated: u32,
    limit: u32,
    audit: Option<Audit>,
    cadence: grana_render::Cadence,
}

const LUMINANCE_BUCKETS: usize = 16;

struct Audit {
    differing: u32,
    delta: u8,
    tiles: usize,
    resident: usize,
    demand: usize,
    iterations: u32,
    natural: Option<Box<Audit>>,
    buckets: Vec<Bucket>,
}

struct Bucket {
    deviations: Vec<u8>,
}

impl Bucket {
    fn rank(&self, per_mille: usize) -> u8 {
        assert!(
            !self.deviations.is_empty(),
            "an audited luminance bucket reports quantiles only with pixels in it"
        );
        let rank = (self.deviations.len() * per_mille / 1000).min(self.deviations.len() - 1);
        let mut sorted = self.deviations.clone();
        sorted.select_nth_unstable(rank);
        sorted[rank]
    }

    fn mean(&self) -> f64 {
        assert!(
            !self.deviations.is_empty(),
            "an audited luminance bucket reports its mean only with pixels in it"
        );
        self.deviations
            .iter()
            .map(|deviation| u64::from(*deviation))
            .sum::<u64>() as f64
            / self.deviations.len() as f64
    }

    fn write(&self, index: usize, text: &mut String) {
        if self.deviations.is_empty() {
            return;
        }
        text.push_str("[[step.luminance]]\n");
        text.push_str(&format!("first = {}\n", index * (256 / LUMINANCE_BUCKETS)));
        text.push_str(&format!("count = {}\n", self.deviations.len()));
        text.push_str(&format!("mean = {:.4}\n", self.mean()));
        text.push_str(&format!("p50 = {}\n", self.rank(500)));
        text.push_str(&format!("p90 = {}\n", self.rank(900)));
        text.push_str(&format!("p99 = {}\n", self.rank(990)));
        text.push_str(&format!("p999 = {}\n", self.rank(999)));
        text.push_str(&format!(
            "max = {}\n",
            self.deviations
                .iter()
                .copied()
                .max()
                .expect("an audited luminance bucket reports its maximum only with pixels in it")
        ));
    }
}

fn deviations(lefts: &[u8], rights: &[u8]) -> (Audit, Vec<u8>) {
    assert_eq!(
        lefts.len(),
        rights.len(),
        "an audit compares equally sized images"
    );
    let mut buckets: Vec<Bucket> = (0..LUMINANCE_BUCKETS)
        .map(|_| Bucket {
            deviations: Vec::new(),
        })
        .collect();
    let mut differing = 0u32;
    let mut delta = 0u8;
    let mut map = vec![0u8; lefts.len()];
    let (captured, _) = lefts.as_chunks::<4>();
    let (reference, _) = rights.as_chunks::<4>();
    for (index, (left, right)) in captured.iter().zip(reference.iter()).enumerate() {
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
        let luminance = 0.2126 * f32::from(right[0])
            + 0.7152 * f32::from(right[1])
            + 0.0722 * f32::from(right[2]);
        let slot = (luminance as usize * LUMINANCE_BUCKETS / 256).min(LUMINANCE_BUCKETS - 1);
        buckets[slot].deviations.push(gap);
        let heat = (u32::from(gap) * 255 / 4).min(255) as u8;
        map[index * 4] = heat;
        map[index * 4 + 1] = heat / 4;
        map[index * 4 + 2] = heat / 8;
        map[index * 4 + 3] = 255;
    }
    (
        Audit {
            differing,
            delta,
            tiles: 0,
            resident: 0,
            demand: 0,
            iterations: 0,
            natural: None,
            buckets,
        },
        map,
    )
}

fn plain_stem(stem: &str) -> Result<String, String> {
    let plain = !stem.is_empty()
        && stem
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        && stem != "..";
    plain
        .then(|| stem.to_string())
        .ok_or_else(|| format!("a session step image name `{stem}` is a plain file name"))
}

pub(crate) enum SessionRun {
    Complete { path: PathBuf, fingerprint: String },
    Planned(grana_plan::Plan),
    UpToDate(grana_plan::Plan),
}

pub(crate) struct Target<'a> {
    pub input: &'a str,
    pub series: usize,
    pub group: Option<&'a str>,
    pub selection: &'a grana_image::Selection,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Overrides {
    pub gpu: Option<u64>,
    pub memory: Option<u64>,
    pub jobs: Option<usize>,
}

struct Invocation<'a> {
    target: Target<'a>,
    script_path: &'a Path,
    dry_run: bool,
    resume: bool,
    overrides: Overrides,
}

pub(crate) fn run(
    target: Target<'_>,
    script_path: &Path,
    stream: &mut Stream,
    control: &mut Input,
    dry_run: bool,
    resume: bool,
    overrides: Overrides,
) -> Result<SessionRun, String> {
    let mut resolved = None;
    let outcome = run_inner(
        Invocation {
            target,
            script_path,
            dry_run,
            resume,
            overrides,
        },
        stream,
        control,
        &mut resolved,
    );
    if let Some((limits, retries)) = resolved {
        crate::resources::report(stream, limits, retries);
    }
    outcome
}

fn run_inner(
    invocation: Invocation<'_>,
    stream: &mut Stream,
    control: &mut Input,
    resolved: &mut Option<(crate::resources::Limits, u64)>,
) -> Result<SessionRun, String> {
    let Invocation {
        target,
        script_path,
        dry_run,
        resume,
        overrides,
    } = invocation;
    let Target {
        input,
        series,
        group,
        selection,
    } = target;
    let script_bytes = std::fs::read(script_path)
        .map_err(|error| format!("failed to read {}: {error}", script_path.display()))?;
    let script = read(script_path)?;
    if script.width == 0 || script.height == 0 {
        return Err("a session script sizes its viewport to at least one pixel".to_string());
    }
    if script.width > 16384 || script.height > 16384 {
        return Err("a session script sizes its viewport within 16384 pixels".to_string());
    }
    if script.steps.is_empty() {
        return Err("a session script holds at least one step".to_string());
    }
    let convention = match script.convention.as_deref() {
        Some(name) => Convention::from_name(name).ok_or_else(|| {
            format!(
                "a session script names the convention `{name}`; use neurological or radiological"
            )
        })?,
        None => Convention::default(),
    };
    if script
        .budget
        .is_some_and(|budget| budget == 0 || budget > (u64::MAX >> 20))
    {
        return Err("a session script budgets a positive whole number of MiB".to_string());
    }
    if script
        .memory_budget
        .is_some_and(|budget| budget == 0 || budget > (u64::MAX >> 20))
    {
        return Err("a session script memory_budget is a positive whole number of MiB".to_string());
    }
    if script.jobs.is_some_and(|jobs| jobs == 0 || jobs > 8) {
        return Err("a session script jobs lies between 1 and 8".to_string());
    }
    let budget = overrides
        .gpu
        .or(script.budget.map(|budget| budget << 20))
        .unwrap_or(grana_render::DEFAULT_BUDGET);
    let memory = overrides
        .memory
        .or(script.memory_budget.map(|budget| budget << 20));
    let jobs = overrides.jobs.or(script.jobs);
    if let Some(limit) = jobs {
        grana_exec::limit(limit);
    }
    grana_plan::validate_target("session", &script.output, grana_plan::Shape::Directory)
        .map_err(|error| error.to_string())?;
    control.poll_cancel(stream);
    if control.cancelled() {
        return Err("cancelled".to_string());
    }
    stream.stage(Stage::Open);
    let cancel = control.cancel().clone();
    let mut session = crate::open::session_cancelled_selected(
        input, series, group, selection, &cancel,
    )
    .map_err(|fault| match fault == grana_i18n::Fault::Cancelled {
        true => "cancelled".to_string(),
        false => fault.to_string(),
    })?;
    let script_digest = grana_file::sha256_bytes(&script_bytes);
    let script_digest = script_digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let scene = session.scene().map(|scene| format!("{:?}", scene.state()));
    let identity = session
        .image()
        .and_then(|image| image.identity())
        .unwrap_or(0);
    let fingerprint = grana_plan::Fingerprint::new("session")
        .field("input", input.as_bytes())
        .field("series", series.to_string())
        .field("script", script_digest)
        .field("output", script.output.to_string_lossy().as_bytes())
        .field("gpu_budget", budget.to_string())
        .field("memory_budget", memory.unwrap_or(0).to_string())
        .field("jobs", jobs.unwrap_or(0).to_string())
        .field("scene", scene.unwrap_or_default())
        .field("identity", identity.to_string())
        .finish();
    let directory = checkpoint_directory(&script.output);
    let resume_saved = match resume && grana_checkpoint::matches(&directory, &fingerprint) {
        true => grana_checkpoint::diagnose(&directory, &script.output)
            .map_or(0, |report| report.saved()),
        false => 0,
    };
    let state = match grana_plan::State::of("session", &script.output, &fingerprint) {
        grana_plan::State::UpToDate => grana_plan::State::UpToDate,
        _ if resume_saved > 0 => grana_plan::State::Resume,
        other => other,
    };
    let mut preview = grana_plan::Plan::new("session", &script.output, fingerprint.clone(), state)
        .step("open", format!("{input} series {series}"))
        .step(
            "prepare",
            format!(
                "{}x{} {} step(s)",
                script.width,
                script.height,
                script.steps.len()
            ),
        )
        .step(
            "resources",
            format!(
                "gpu_budget_bytes={budget} memory_budget_bytes={} jobs={}",
                memory.unwrap_or(0),
                jobs.unwrap_or(0)
            ),
        );
    if resume_saved > 0 {
        preview = preview.step(
            "resume",
            format!("from step {} of {}", resume_saved + 1, script.steps.len()),
        );
    }
    for (index, step) in script.steps.iter().enumerate() {
        let label = step
            .name
            .clone()
            .or_else(|| step.image.clone())
            .unwrap_or_else(|| format!("step {}", index + 1));
        preview = preview.step("render", format!("{} {label}", index + 1));
    }
    preview = preview.step(
        "write",
        format!(
            "write report to {}",
            script.output.join("report.toml").display()
        ),
    );
    stream.emit("plan", preview.event());
    if dry_run {
        return Ok(SessionRun::Planned(preview));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(SessionRun::UpToDate(preview));
    }
    std::fs::create_dir_all(&script.output).map_err(|error| {
        format!(
            "failed to create the folder {}: {error}",
            script.output.display()
        )
    })?;
    stream.stage(Stage::Prepare);
    let headless = Headless::shared()?;
    if script
        .timeout
        .is_some_and(|timeout| timeout == 0 || timeout > 86400)
    {
        return Err("a session script times out between 1 and 86400 seconds".to_string());
    }
    *resolved = Some((
        crate::resources::Limits {
            gpu: Some(budget),
            memory,
            jobs,
        },
        0,
    ));
    let mut engine = Engine::new(
        &headless.device,
        &headless.queue,
        headless.format(),
        headless.pipelines(),
    )?;
    if !matches!(script.delivery.as_deref(), None | Some("interactive")) {
        engine.set_profiling(true);
    }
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
            Driving::Interactive
        }
        Some("capture") => Driving::Captured(script.samples.unwrap_or(0)),
        Some("exact") => Driving::Exact(
            script
                .samples
                .filter(|samples| *samples > 0)
                .ok_or("a session script counts exact samples")?,
        ),
        Some(other) => {
            return Err(format!(
                "a session script drives `interactive`, `capture` or `exact` delivery, not `{other}`"
            ));
        }
    };
    for step in &script.steps {
        if let Some(image) = &step.image {
            plain_stem(image)?;
        }
        if step.width.is_some_and(|width| width == 0 || width > 16384)
            || step
                .height
                .is_some_and(|height| height == 0 || height > 16384)
        {
            return Err("a session step sizes its viewport within 16384 pixels".to_string());
        }
    }
    let mut checkpoint =
        grana_checkpoint::Checkpoint::open(&directory, &script.output, &fingerprint, resume)
            .map_err(|error| error.to_string())?;
    let resumed = checkpoint.blocks().len();
    if resumed > 0 {
        stream.emit("resumed", resumed);
    }
    let mut driver = Driver {
        engine: &mut engine,
        headless: &headless,
        session: &mut session,
        camera: Camera::new(35.0),
        convention,
        size,
        budget,
        memory,
        samples,
        limit,
        output: &script.output,
        stream,
        control,
    };
    let total = script.steps.len();
    let mut fragments: Vec<String> = Vec::with_capacity(total);
    for (index, step) in script.steps.iter().enumerate() {
        driver.poll();
        if driver.cancelled() {
            let _ = write_report(
                &script.output.join("report.toml"),
                &fragments,
                Some((index, "cancelled")),
            );
            return Err("cancelled".to_string());
        }
        if index < resumed {
            if let Err(detail) = driver.apply_only(step) {
                let _ = write_report(
                    &script.output.join("report.toml"),
                    &fragments,
                    Some((index, detail.as_str())),
                );
                return Err(detail);
            }
            let fragment = checkpoint.value(index).unwrap_or_default().to_string();
            fragments.push(fragment);
            driver.stream.progress("session", index + 1, total);
            continue;
        }
        driver
            .stream
            .stage_detail(Stage::Render, format!("{} {total}", index + 1));
        match driver.drive(step, index) {
            Ok(row) => {
                let fragment = row_text(&row);
                let files = step_files(&script.output, step, index, &row)?;
                if let Err(error) = checkpoint.record(index, Some(&fragment), &files) {
                    let _ = write_report(
                        &script.output.join("report.toml"),
                        &fragments,
                        Some((index, error.to_string().as_str())),
                    );
                    return Err(error.to_string());
                }
                fragments.push(fragment);
                driver.stream.progress("session", index + 1, total);
            }
            Err(detail) => {
                if let Err(error) = write_report(
                    &script.output.join("report.toml"),
                    &fragments,
                    Some((index, detail.as_str())),
                ) {
                    grana_log::warn!(
                        target: "grana::session",
                        %error,
                        "the partial session report could not be written"
                    );
                }
                return Err(detail);
            }
        }
    }
    let path = script.output.join("report.toml");
    write_report(&path, &fragments, None)?;
    checkpoint.complete().map_err(|error| error.to_string())?;
    let residency = driver.engine.statistics().residency();
    grana_metric::observe_gpu(residency);
    Ok(SessionRun::Complete { path, fingerprint })
}

fn step_files(output: &Path, step: &Step, index: usize, row: &Row) -> Result<Vec<PathBuf>, String> {
    let stem = match &step.image {
        Some(image) => plain_stem(image)?,
        None => format!("{:02}", index + 1),
    };
    let mut files = vec![output.join(format!("{stem}.png"))];
    if step.audit == Some(true) {
        files.push(output.join(format!("{stem}-reference.png")));
        files.push(output.join(format!("{stem}-deviation.png")));
        if row
            .audit
            .as_ref()
            .is_some_and(|audit| audit.natural.is_some())
        {
            files.push(output.join(format!("{stem}-natural.png")));
            files.push(output.join(format!("{stem}-natural-deviation.png")));
        }
    }
    Ok(files)
}

fn read(path: &Path) -> Result<Script, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("failed to parse {}: {error}", path.display()))
}

fn apply(
    session: &mut Session,
    camera: &mut Camera,
    step: &Step,
    size: [u32; 2],
    convention: Convention,
) -> Result<(), String> {
    if let Some(projection) = step.projection.as_deref() {
        let projection = parse_projection(projection).ok_or_else(|| {
            format!("`{projection}` names no projection; use maximum, blend or shading")
        })?;
        set_projection(session, projection);
    }
    if let Some(opacity) = step.opacity {
        if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
            return Err(
                "a session step scales channel opacity inside the unit interval".to_string(),
            );
        }
        let channels = session.scene().map_or(0, |scene| scene.channels.len());
        for channel in 0..channels {
            session.execute(Command::SetChannelOpacity { channel, opacity });
        }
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
    if let Some(axis) = step.slice {
        if axis > 2 {
            return Err("a session step slices along axis 0, 1 or 2".to_string());
        }
        let Some(scene) = session.scene() else {
            return Err("a session step slices an open dataset".to_string());
        };
        let pyramid = scene.dataset.pyramid();
        let level = pyramid.level(0);
        let frame = pyramid.slice_frame(axis, convention);
        if camera.slice().is_none_or(|slice| slice.axis() != axis) {
            let index = frame.count() / 2;
            camera.set_slice(grana_display::Slice::new(
                axis,
                frame.right(),
                frame.up(),
                frame.step(),
            ));
            camera.fit_slice(
                glam::Vec3::from(level.slice_center(axis, index)),
                frame.half_width(),
                frame.half_height(),
                aspect,
            );
        }
    }
    if let Some(at) = step.slice_depth {
        if !at.is_finite() || !(0.0..=1.0).contains(&at) {
            return Err("a session step moves a slice inside the unit interval".to_string());
        }
        let Some(slice) = camera.slice() else {
            return Err("a session step moves a slice it has not entered".to_string());
        };
        let Some(scene) = session.scene() else {
            return Err("a session step slices an open dataset".to_string());
        };
        let level = scene.dataset.pyramid().level(0);
        let frame = level.slice_frame(slice.axis());
        let last = frame.count().saturating_sub(1);
        if last > 0 {
            let index = (at * last as f32).round() as u32;
            let center = glam::Vec3::from(level.slice_center(slice.axis(), index));
            let offset = camera.pivot() - center;
            let in_plane =
                slice.right() * offset.dot(slice.right()) + slice.up() * offset.dot(slice.up());
            camera.place_slice(center + in_plane);
        }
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
        session.apply_look(&sample.look);
    }
    if let Some(at) = step.keyframe {
        let duration = session.timeline().duration();
        if !at.is_finite() || at < 0.0 || at > duration {
            return Err(format!(
                "a keyframe position lies on the timeline's {duration:.1} seconds, not {at}"
            ));
        }
        let (time, look) = session
            .scene()
            .map_or((0, grana_animation::Look::empty()), |scene| {
                (scene.time(), scene.look())
            });
        session.insert_keyframe(grana_animation::Keyframe {
            at,
            time,
            camera: camera.state(),
            look,
        });
    }
    Ok(())
}

fn parse_projection(value: &str) -> Option<Projection> {
    match value {
        "maximum" | "mip" => Some(Projection::Maximum),
        "blend" => Some(Projection::Blend),
        "shading" => Some(Projection::Shading),
        _ => None,
    }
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

#[derive(Clone, Copy, PartialEq)]
enum Driving {
    Interactive,
    Captured(u32),
    Exact(u32),
}

impl Driving {
    fn interactive(self) -> bool {
        matches!(self, Self::Interactive)
    }
}

struct Driver<'a> {
    engine: &'a mut Engine,
    headless: &'a Headless,
    session: &'a mut Session,
    camera: Camera,
    convention: Convention,
    size: [u32; 2],
    budget: u64,
    memory: Option<u64>,
    samples: Driving,
    limit: Duration,
    output: &'a Path,
    stream: &'a mut Stream,
    control: &'a mut Input,
}

impl Driver<'_> {
    fn poll(&mut self) {
        let Self {
            control, stream, ..
        } = self;
        control.poll_cancel(stream);
    }

    fn cancelled(&self) -> bool {
        self.control.cancelled()
    }

    fn apply_only(&mut self, step: &Step) -> Result<(), String> {
        let size = [
            step.width.unwrap_or(self.size[0]),
            step.height.unwrap_or(self.size[1]),
        ];
        apply(self.session, &mut self.camera, step, size, self.convention)
    }

    fn drive(&mut self, step: &Step, index: usize) -> Result<Row, String> {
        let size = [
            step.width.unwrap_or(self.size[0]),
            step.height.unwrap_or(self.size[1]),
        ];
        if size[0] == 0 || size[1] == 0 {
            return Err("a session step sizes its viewport to at least one pixel".to_string());
        }
        self.engine.reset_cadence();
        self.engine.set_level_pin(step.level);
        apply(self.session, &mut self.camera, step, size, self.convention)?;
        let started = Instant::now();
        let mut iterations = 0u32;
        let mut info = grana_render::FrameInfo::default();
        let mut drawn = false;
        let mut idle_iterations = 0u32;
        let mut idle_submissions = 0u64;
        let mut cadence_span: Option<(grana_render::Cadence, u32)> = None;
        let mut memory_reported = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let mut phases = Phases::default();
        const IDLE_PROOF: u32 = 12;
        loop {
            let looping = Instant::now();
            self.poll();
            if self.cancelled() {
                return Err("cancelled".to_string());
            }
            if let Some(report) = grana_gpu::health() {
                return Err(report.detail);
            }
            if let Some(budget) = self.memory {
                let live = crate::resources::live_memory();
                if live > budget {
                    crate::resources::evict_decode(self.stream, "session-memory");
                    self.engine.evict_caches();
                    let live = crate::resources::live_memory();
                    if live > budget {
                        return Err(format!(
                            "the session exceeded the memory budget: live_bytes={live} budget_bytes={budget}; lower --jobs, raise --memory-budget or reduce the viewport, then rerun with --resume to continue from verified step checkpoints"
                        ));
                    }
                }
            }
            let residency = self.engine.statistics().residency();
            if residency > self.budget {
                self.engine.evict_caches();
                let residency = self.engine.statistics().residency();
                if residency > self.budget {
                    return Err(format!(
                        "the session exceeded the graphics budget: residency_bytes={residency} budget_bytes={}; lower --jobs or raise --budget, then rerun with --resume to continue from verified step checkpoints",
                        self.budget
                    ));
                }
                self.stream.emit(
                    "budget",
                    format!(
                        "action=evict cache=engine residency_bytes={residency} budget_bytes={}",
                        self.budget
                    ),
                );
            }
            if memory_reported.elapsed() >= Duration::from_secs(1) {
                let reporting = Instant::now();
                memory_reported = Instant::now();
                let statistics = self.engine.statistics();
                grana_metric::observe_gpu(statistics.residency());
                let reads = self.session.reads();
                let cadence = self.engine.cadence();
                let span = cadence_span.get_or_insert((cadence, iterations));
                let frames = iterations.saturating_sub(span.1).max(1) as f64;
                let total = cadence.total() - span.0.total();
                let prepared = cadence.prepared() - span.0.prepared();
                let encode = cadence.encode() - span.0.encode();
                let submit = cadence.submit() - span.0.submit();
                let waited = cadence.waited() - span.0.waited();
                *span = (cadence, iterations);
                let taken_phases = std::mem::take(&mut phases);
                let loops = taken_phases.loops;
                let scale = 100.0 / (loops.max(1) as f64);
                grana_log::info!(
                    target: "grana::render",
                    loops,
                    poll_ms = (taken_phases.polled * scale) as u32,
                    exchange_ms = (taken_phases.exchanged * scale) as u32,
                    draw_ms = (taken_phases.drew * scale) as u32,
                    loop_ms = (taken_phases.looped * scale) as u32,
                    take_ms = (taken_phases.taken * scale) as u32,
                    upload_ms = (taken_phases.uploaded * scale) as u32,
                    plan_ms = (taken_phases.planned * scale) as u32,
                    admit_ms = (taken_phases.admission * scale) as u32,
                    admitted = taken_phases.admitted as u32,
                    bricks = taken_phases.bricks as u32,
                    frame_ms = ((total / frames) * 100.0) as u32,
                    prepared_ms = ((prepared / frames) * 100.0) as u32,
                    encode_ms = ((encode / frames) * 100.0) as u32,
                    submit_ms = ((submit / frames) * 100.0) as u32,
                    waited_ms = ((waited / frames) * 100.0) as u32,
                    drained = cadence.drained(),
                    uploads = statistics.uploads(),
                    rewritten = statistics.rewritten(),
                    churned = statistics.churned(),
                    denied = statistics.denied(),
                    dropped = statistics.dropped(),
                    superseded = statistics.superseded(),
                    evictions = statistics.evictions(),
                    resident = statistics.resident(),
                    staged_mib = statistics.staged() / (1 << 20),
                    payload_mib = statistics.payload() / (1 << 20),
                    read_started = reads.started,
                    read_delivered = reads.delivered,
                    read_dropped = reads.dropped,
                    shelf_hits = reads.held,
                    iterations,
                    accumulated = info.accumulated,
                    limit = info.limit,
                    report_ms = (reporting.elapsed().as_secs_f64() * 1000.0) as u32,
                    "the renderer reports its streaming counters"
                );
            }
            let polling = Instant::now();
            self.session.poll();
            let polled = polling.elapsed().as_secs_f64();
            let exchanging = Instant::now();
            let cost = exchange(self.engine, self.session);
            let exchanged = exchanging.elapsed().as_secs_f64();
            let drawing = Instant::now();
            let mut submitted = 0u64;
            if let Some(scene) = self.session.scene() {
                if !self.engine.holds(scene.dataset.pyramid()) {
                    self.engine.set_dataset(
                        &self.headless.device,
                        scene,
                        self.session.image(),
                        self.budget,
                        size,
                    )?;
                }
                let overlays = grana_engine::overlays(scene);
                let delivery = match self.samples {
                    Driving::Captured(0) => grana_render::Delivery::captured(None),
                    Driving::Captured(samples) => grana_render::Delivery::captured(Some(
                        NonZeroU32::new(samples)
                            .expect("a session script counts at least one sample per capture"),
                    )),
                    Driving::Exact(samples) => grana_render::Delivery::exact(
                        NonZeroU32::new(samples)
                            .expect("a session script counts at least one exact sample"),
                    ),
                    Driving::Interactive => grana_render::Delivery::IMMEDIATE,
                };
                self.engine.draw(
                    &self.headless.device,
                    &self.headless.queue,
                    View {
                        slot: grana_render::SlotId::PRIMARY,
                        scene,
                        camera: &self.camera,
                        size,
                        delivery,
                        overlays: &overlays,
                    },
                )?;
                iterations += 1;
                info = self.engine.info(grana_render::SlotId::PRIMARY);
                submitted = info.submissions;
                drawn = true;
            }
            let drew = drawing.elapsed().as_secs_f64();
            phases.loops += 1;
            phases.polled += polled;
            phases.exchanged += exchanged;
            phases.drew += drew;
            phases.taken += cost.taken;
            phases.uploaded += cost.uploaded;
            phases.planned += cost.planned;
            phases.admission += cost.admission;
            phases.admitted += cost.admitted;
            phases.bricks += f64::from(cost.bricks);
            if converged(self.session, self.engine, info, drawn) {
                if self.samples.interactive() {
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
                    "step {} never converged within {} seconds: level {}, {} of {} bricks resident in {} slots, truncated {}, presentable {}, working {}, retrying {}, surfaces {}, requests {}, prefetch {}, drawn {}, accumulated {} of {}",
                    index + 1,
                    self.limit.as_secs(),
                    info.view.level,
                    info.view.resident,
                    info.view.demand,
                    info.view.capacity,
                    info.truncated,
                    info.presentable(),
                    self.session.working(),
                    self.session.retrying(),
                    self.session.surfaces_settled(),
                    self.engine.requests_pending(),
                    self.engine.prefetch_pending(),
                    drawn,
                    info.accumulated,
                    info.limit,
                ));
            }
            std::thread::sleep(IDLE_POLL);
            let looped = looping.elapsed().as_secs_f64();
            phases.looped += looped;
        }
        let cadence = self.engine.cadence();
        let (pixels, image_size) = self.engine.read_image(
            &self.headless.device,
            &self.headless.queue,
            grana_render::SlotId::PRIMARY,
        )?;
        let stem = match &step.image {
            Some(image) => plain_stem(image)?,
            None => format!("{:02}", index + 1),
        };
        let orientation = self
            .session
            .scene()
            .map(|scene| {
                let (kind, right, up) = match self.camera.slice() {
                    Some(slice) => (ViewKind::Slice, slice.right(), slice.up()),
                    None => (ViewKind::Volume, self.camera.right(), self.camera.up()),
                };
                DisplayOrientation::new(
                    self.convention,
                    kind,
                    scene.dataset.pyramid().anatomy(),
                    right,
                    up,
                )
                .encode()
            })
            .unwrap_or_default();
        let audit = match step.audit {
            Some(true) => {
                if self.samples.interactive() {
                    return Err(
                        "a session step audits a capture convergence, not interactive playback"
                            .to_string(),
                    );
                }
                let (pin, dual) = match step.reference.as_deref() {
                    None | Some("truth") => (Some(0), false),
                    Some("natural") => (None, false),
                    Some("both") => (Some(0), true),
                    Some(other) => {
                        return Err(format!(
                            "a session step references `truth`, `natural` or `both`, not `{other}`"
                        ));
                    }
                };
                let reference = self.reference(size, pin)?;
                let raster = grana_raster::Raster::new(
                    image_size[0],
                    image_size[1],
                    reference.pixels.clone(),
                );
                let path = self.output.join(format!("{stem}-reference.png"));
                grana_raster::write_with_text(
                    &path,
                    &raster,
                    Some((ORIENTATION_KEY, orientation.as_str())),
                )
                .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
                let (mut audit, map) = deviations(&pixels, &reference.pixels);
                audit.tiles = reference.tiles;
                audit.resident = reference.resident;
                audit.demand = reference.demand;
                audit.iterations = reference.iterations;
                let heatmap = grana_raster::Raster::new(image_size[0], image_size[1], map);
                let path = self.output.join(format!("{stem}-deviation.png"));
                grana_raster::write_with_text(
                    &path,
                    &heatmap,
                    Some((ORIENTATION_KEY, orientation.as_str())),
                )
                .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
                if dual {
                    let natural = self.reference(size, None)?;
                    let raster = grana_raster::Raster::new(
                        image_size[0],
                        image_size[1],
                        natural.pixels.clone(),
                    );
                    let path = self.output.join(format!("{stem}-natural.png"));
                    grana_raster::write_with_text(
                        &path,
                        &raster,
                        Some((ORIENTATION_KEY, orientation.as_str())),
                    )
                    .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
                    let (mut secondary, map) = deviations(&pixels, &natural.pixels);
                    secondary.tiles = natural.tiles;
                    secondary.resident = natural.resident;
                    secondary.demand = natural.demand;
                    secondary.iterations = natural.iterations;
                    let heatmap = grana_raster::Raster::new(image_size[0], image_size[1], map);
                    let path = self.output.join(format!("{stem}-natural-deviation.png"));
                    grana_raster::write_with_text(
                        &path,
                        &heatmap,
                        Some((ORIENTATION_KEY, orientation.as_str())),
                    )
                    .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
                    audit.natural = Some(Box::new(secondary));
                }
                Some(audit)
            }
            Some(false) | None => None,
        };
        let raster = grana_raster::Raster::new(image_size[0], image_size[1], pixels);
        let image = format!("{stem}.png");
        let path = self.output.join(&image);
        self.stream.stage_detail(Stage::Write, &image);
        grana_raster::write_with_text(
            &path,
            &raster,
            Some((ORIENTATION_KEY, orientation.as_str())),
        )
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;
        let time = self.session.scene().map_or(0, |scene| scene.time());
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
            idle_iterations,
            idle_submissions,
            image,
            accumulated: info.accumulated,
            limit: info.limit,
            audit,
            cadence,
        })
    }

    fn reference(&mut self, size: [u32; 2], pin: Option<usize>) -> Result<Reference, String> {
        self.engine.set_level_pin(pin);
        let camera = self.camera.clone();
        match self.reference_pass(&camera, size)? {
            Pass::Complete {
                pixels,
                resident,
                demand,
                iterations,
            } => {
                return Ok(Reference {
                    pixels,
                    tiles: 1,
                    resident,
                    demand,
                    iterations,
                });
            }
            Pass::Incomplete => {}
        }
        self.reference_tiled(&camera, size)
    }

    fn reference_tiled(&mut self, camera: &Camera, size: [u32; 2]) -> Result<Reference, String> {
        let mut side = REFERENCE_TILE;
        loop {
            match self.reference_grid(camera, size, side)? {
                Grid::Complete(reference) => return Ok(reference),
                Grid::Incomplete(tile) => {
                    if side <= REFERENCE_FLOOR {
                        return Err(format!(
                            "an audit reference tile at {},{} never reaches complete level zero residency",
                            tile.origin[0], tile.origin[1],
                        ));
                    }
                    side /= 2;
                }
            }
        }
    }

    fn reference_grid(
        &mut self,
        camera: &Camera,
        size: [u32; 2],
        side: u32,
    ) -> Result<Grid, String> {
        let tiles = grana_display::Tile::grid(size, side);
        let count = tiles.len();
        let mut pixels = vec![0u8; size[0] as usize * size[1] as usize * 4];
        let mut resident = 0usize;
        let mut demand = 0usize;
        let mut iterations = 0u32;
        for tile in tiles {
            let tiled = camera.tiled(tile);
            let pass = self.reference_pass(&tiled, tile.size)?;
            let Pass::Complete {
                pixels: fragment,
                resident: tile_resident,
                demand: tile_demand,
                iterations: tile_iterations,
            } = pass
            else {
                return Ok(Grid::Incomplete(tile));
            };
            resident = resident.max(tile_resident);
            demand = demand.max(tile_demand);
            iterations = iterations.saturating_add(tile_iterations);
            let stride = tile.size[0] as usize * 4;
            for row in 0..tile.size[1] as usize {
                let source = row * stride;
                let target = ((tile.origin[1] as usize + row) * size[0] as usize
                    + tile.origin[0] as usize)
                    * 4;
                pixels[target..target + stride].copy_from_slice(&fragment[source..source + stride]);
            }
        }
        Ok(Grid::Complete(Reference {
            pixels,
            tiles: count,
            resident,
            demand,
            iterations,
        }))
    }

    fn reference_pass(&mut self, camera: &Camera, size: [u32; 2]) -> Result<Pass, String> {
        self.engine.restart_capture();
        let counted = match self.samples {
            Driving::Interactive => None,
            Driving::Captured(samples) | Driving::Exact(samples) => Some(samples),
        };
        let depth = counted
            .and_then(NonZeroU32::new)
            .map_or(8192, |samples| samples.get().saturating_mul(2).max(8192));
        let reference = grana_render::Delivery::exact(
            NonZeroU32::new(depth).expect("an audit deepens the sample count"),
        );
        let mut iterations = 0u32;
        let started = Instant::now();
        loop {
            self.poll();
            if self.cancelled() {
                return Err("cancelled".to_string());
            }
            if let Some(report) = grana_gpu::health() {
                return Err(report.detail);
            }
            self.session.poll();
            exchange(self.engine, self.session);
            if let Some(scene) = self.session.scene() {
                let overlays = grana_engine::overlays(scene);
                self.engine.draw(
                    &self.headless.device,
                    &self.headless.queue,
                    View {
                        slot: grana_render::SlotId::PRIMARY,
                        scene,
                        camera,
                        size,
                        delivery: reference,
                        overlays: &overlays,
                    },
                )?;
                iterations += 1;
                let info = self.engine.info(grana_render::SlotId::PRIMARY);
                if info.accumulated >= reference.samples()
                    && converged_presentable(self.session, self.engine, info)
                {
                    let view = info.view;
                    if view.demand == 0 || view.resident >= view.demand {
                        let (pixels, _) = self.engine.read_image(
                            &self.headless.device,
                            &self.headless.queue,
                            grana_render::SlotId::PRIMARY,
                        )?;
                        return Ok(Pass::Complete {
                            pixels,
                            resident: view.resident,
                            demand: view.demand,
                            iterations,
                        });
                    }
                    return Ok(Pass::Incomplete);
                }
            }
            if iterations > 100000 || started.elapsed() >= self.limit {
                return Ok(Pass::Incomplete);
            }
            std::thread::sleep(IDLE_POLL);
        }
    }
}

const REFERENCE_TILE: u32 = 512;

const REFERENCE_FLOOR: u32 = 64;

struct Reference {
    pixels: Vec<u8>,
    tiles: usize,
    resident: usize,
    demand: usize,
    iterations: u32,
}

enum Pass {
    Complete {
        pixels: Vec<u8>,
        resident: usize,
        demand: usize,
        iterations: u32,
    },
    Incomplete,
}

enum Grid {
    Complete(Reference),
    Incomplete(grana_display::Tile),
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
}

#[derive(Default)]
struct Phases {
    loops: u64,
    polled: f64,
    exchanged: f64,
    drew: f64,
    looped: f64,
    taken: f64,
    uploaded: f64,
    planned: f64,
    admission: f64,
    admitted: f64,
    bricks: f64,
}

struct ExchangeCost {
    bricks: u32,
    taken: f64,
    uploaded: f64,
    planned: f64,
    admission: f64,
    admitted: f64,
}

fn exchange(engine: &mut Engine, session: &mut Session) -> ExchangeCost {
    let damages = session.take_damage();
    if !damages.is_empty() {
        engine.damage(&damages);
    }
    let taking = std::time::Instant::now();
    let bricks = session.take_bricks(engine.staging_room());
    let taken = taking.elapsed().as_secs_f64();
    let uploading = std::time::Instant::now();
    let count = bricks.len() as u32;
    if !bricks.is_empty() {
        engine.upload(&bricks);
    }
    let uploaded = uploading.elapsed().as_secs_f64();
    let abandoned = session.take_abandoned();
    if !abandoned.is_empty() {
        engine.abandon(&abandoned);
    }
    let retries = session.take_retries();
    if !retries.is_empty() {
        engine.retry(&retries);
    }
    let polling_requests = std::time::Instant::now();
    let time = session.scene().map_or(0, |scene| scene.time());
    let mut admitted = 0.0;
    let mut admission = 0.0;
    if let Some(requests) =
        engine.poll_requests(session.pending_requests(), session.held_requests())
    {
        admitted = requests.volume.len() as f64;
        let admit_start = std::time::Instant::now();
        session.request(grana_session::Stream {
            time,
            wanted: &requests.wanted,
            volume: &requests.volume,
            prefetch: &requests.prefetch,
        });
        admission = admit_start.elapsed().as_secs_f64();
    }
    let polled_requests = polling_requests.elapsed().as_secs_f64();
    ExchangeCost {
        bricks: count,
        taken,
        uploaded,
        planned: polled_requests - admission,
        admission,
        admitted,
    }
}

fn row_text(row: &Row) -> String {
    let mut text = String::new();
    text.push_str("[[step]]\n");
    text.push_str(&format!(
        "name = {}\n",
        toml::Value::String(row.name.clone())
    ));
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
    text.push_str(&format!("idle_iterations = {}\n", row.idle_iterations));
    text.push_str(&format!("idle_submissions = {}\n", row.idle_submissions));
    text.push_str(&format!("accumulated = {}\n", row.accumulated));
    text.push_str(&format!("limit = {}\n", row.limit));
    if row.cadence.quanta() > 0 {
        text.push_str(&format!("cadence_quanta = {}\n", row.cadence.quanta()));
        text.push_str(&format!("cadence_encode = {:.4}\n", row.cadence.encode()));
        text.push_str(&format!("cadence_submit = {:.4}\n", row.cadence.submit()));
        text.push_str(&format!("cadence_waited = {:.4}\n", row.cadence.waited()));
    }
    text.push_str(&format!(
        "image = {}\n",
        toml::Value::String(row.image.clone())
    ));
    if let Some(audit) = row.audit.as_ref() {
        text.push_str(&format!("audit_pixels = {}\n", audit.differing));
        text.push_str(&format!("audit_delta = {}\n", audit.delta));
        text.push_str(&format!("audit_tiles = {}\n", audit.tiles));
        text.push_str(&format!("audit_resident = {}\n", audit.resident));
        text.push_str(&format!("audit_demand = {}\n", audit.demand));
        text.push_str(&format!("audit_iterations = {}\n", audit.iterations));
        if let Some(natural) = audit.natural.as_ref() {
            text.push_str(&format!("natural_pixels = {}\n", natural.differing));
            text.push_str(&format!("natural_delta = {}\n", natural.delta));
            text.push_str(&format!("natural_iterations = {}\n", natural.iterations));
        }
        for (index, bucket) in audit.buckets.iter().enumerate() {
            bucket.write(index, &mut text);
        }
    }
    text
}

fn write_report(
    path: &Path,
    fragments: &[String],
    failure: Option<(usize, &str)>,
) -> Result<(), String> {
    let mut text = String::new();
    if let Some((index, detail)) = failure {
        text.push_str(&format!("failed_step = {index}\n"));
        text.push_str(&format!(
            "failure = {}\n",
            toml::Value::String(detail.to_string())
        ));
    }
    for fragment in fragments {
        text.push_str(fragment);
    }
    std::fs::write(path, text)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}
