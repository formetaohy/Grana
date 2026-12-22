use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_core::{Convention, Pyramid, Region};
use grana_display::{Camera, CameraState, OutputSize};
use grana_scene::animation::Look;

const WIDE_CEILING: u64 = 1 << 30;

pub const SAMPLES: NonZeroU32 =
    NonZeroU32::new(32).expect("an export draws a positive number of samples");

#[derive(Clone, Debug)]
pub struct Pose {
    pub time: u32,
    pub camera: CameraState,
    pub look: Option<Look>,
}

pub(crate) enum Destination {
    Image {
        path: PathBuf,
    },
    Figure {
        path: PathBuf,
    },
    Lineage {
        path: PathBuf,
        set: grana_scene::ObjectSetId,
    },
    Chart {
        path: PathBuf,
        page: grana_chart::Page,
    },
    Movie {
        path: PathBuf,
    },
    Sequence {
        directory: PathBuf,
        stem: String,
    },
    Frames {
        directory: PathBuf,
        stem: String,
    },
    Picture,
}

pub fn poses(timeline: &grana_scene::animation::Timeline) -> Vec<Pose> {
    (0..timeline.frames())
        .filter_map(|frame| timeline.sample_frame(frame))
        .map(|sample| Pose {
            time: sample.time,
            camera: sample.camera,
            look: (!sample.look.is_empty()).then_some(sample.look),
        })
        .collect()
}

pub fn frame_poses(frames: u32, camera: CameraState) -> Vec<Pose> {
    (0..frames)
        .map(|time| Pose {
            time,
            camera,
            look: None,
        })
        .collect()
}

pub fn movie_poses(
    timeline: &grana_scene::animation::Timeline,
    frames: u32,
    camera: CameraState,
) -> Vec<Pose> {
    match timeline.is_empty() {
        true => frame_poses(frames, camera),
        false => poses(timeline),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Overlay {
    Full,
    Panel,
    None,
}

pub struct Plan {
    destination: Destination,
    size: OutputSize,
    transparent: bool,
    poses: Vec<Pose>,
    fps: u32,
    region: Region,
    samples: NonZeroU32,
    overlay: Overlay,
    resume: bool,
    fingerprint: Option<String>,
    convention: Convention,
}

impl Plan {
    fn common(
        destination: Destination,
        size: OutputSize,
        transparent: bool,
        poses: Vec<Pose>,
        fps: u32,
        region: Region,
        samples: NonZeroU32,
    ) -> Self {
        Self {
            destination,
            size,
            transparent,
            poses,
            fps,
            region,
            samples,
            overlay: Overlay::Full,
            resume: false,
            fingerprint: None,
            convention: Convention::default(),
        }
    }

    pub fn with_resume(mut self, resume: bool) -> Self {
        self.resume = resume;
        self
    }

    pub fn with_convention(mut self, convention: Convention) -> Self {
        self.convention = convention;
        self
    }

    pub fn with_fingerprint(mut self, fingerprint: String) -> Self {
        self.fingerprint = Some(fingerprint);
        self
    }

    pub fn image(
        path: PathBuf,
        size: OutputSize,
        transparent: bool,
        pose: Pose,
        region: Region,
    ) -> Self {
        Self::common(
            Destination::Image { path },
            size,
            transparent,
            vec![pose],
            0,
            region,
            SAMPLES,
        )
    }

    pub fn panel(path: PathBuf, size: OutputSize, pose: Pose, region: Region) -> Self {
        let mut plan = Self::common(
            Destination::Image { path },
            size,
            false,
            vec![pose],
            0,
            region,
            SAMPLES,
        );
        plan.overlay = Overlay::Panel;
        plan
    }

    pub fn figure(
        path: PathBuf,
        size: OutputSize,
        transparent: bool,
        pose: Pose,
        region: Region,
    ) -> Self {
        Self::common(
            Destination::Figure { path },
            size,
            transparent,
            vec![pose],
            0,
            region,
            SAMPLES,
        )
    }

    pub fn chart(path: PathBuf, page: grana_chart::Page, pose: Pose, region: Region) -> Self {
        let size = page.size();
        Self::common(
            Destination::Chart { path, page },
            OutputSize::of(size[0], size[1]),
            false,
            vec![pose],
            0,
            region,
            SAMPLES,
        )
    }

    pub fn lineage(
        path: PathBuf,
        set: grana_scene::ObjectSetId,
        size: OutputSize,
        pose: Pose,
        region: Region,
    ) -> Self {
        Self::common(
            Destination::Lineage { path, set },
            size,
            false,
            vec![pose],
            0,
            region,
            SAMPLES,
        )
    }

    pub fn movie(
        path: PathBuf,
        size: OutputSize,
        transparent: bool,
        poses: Vec<Pose>,
        fps: u32,
        region: Region,
    ) -> Self {
        Self::common(
            Destination::Movie { path },
            size,
            transparent,
            poses,
            fps,
            region,
            SAMPLES,
        )
    }

    pub fn sequence(
        directory: PathBuf,
        stem: String,
        size: OutputSize,
        transparent: bool,
        poses: Vec<Pose>,
        region: Region,
    ) -> Self {
        Self::common(
            Destination::Sequence { directory, stem },
            size,
            transparent,
            poses,
            0,
            region,
            SAMPLES,
        )
    }

    pub(crate) fn chunk(&self, destination: Destination, poses: Vec<Pose>, suffix: &str) -> Self {
        Self {
            destination,
            size: self.size,
            transparent: self.transparent,
            poses,
            fps: self.fps,
            region: self.region,
            samples: self.samples,
            overlay: self.overlay,
            resume: false,
            fingerprint: Some(match &self.fingerprint {
                Some(fingerprint) => format!("{fingerprint}|{suffix}"),
                None => suffix.to_string(),
            }),
            convention: self.convention,
        }
    }

    pub fn picture(size: OutputSize, pose: Pose, region: Region, samples: NonZeroU32) -> Self {
        let mut plan = Self::common(
            Destination::Picture,
            size,
            false,
            vec![pose],
            0,
            region,
            samples,
        );
        plan.overlay = Overlay::None;
        plan
    }

    pub(crate) fn destination(&self) -> &Destination {
        &self.destination
    }

    pub(crate) fn size(&self) -> OutputSize {
        self.size
    }

    pub(crate) fn transparent(&self) -> bool {
        self.transparent
    }

    pub(crate) fn poses(&self) -> &[Pose] {
        &self.poses
    }

    pub(crate) fn region(&self) -> Region {
        self.region
    }

    pub(crate) fn samples(&self) -> NonZeroU32 {
        self.samples
    }

    pub(crate) fn fps(&self) -> u32 {
        self.fps
    }

    pub(crate) fn overlay(&self) -> Overlay {
        self.overlay
    }

    pub(crate) fn resume(&self) -> bool {
        self.resume
    }

    pub(crate) fn convention(&self) -> Convention {
        self.convention
    }

    pub fn output_size(&self) -> [u32; 2] {
        self.size.to_array()
    }

    pub fn frame_count(&self) -> usize {
        self.poses.len()
    }

    pub fn fingerprint(&self) -> String {
        let kind = match &self.destination {
            Destination::Sequence { stem, .. } => format!("sequence|{stem}"),
            Destination::Frames { stem, .. } => format!("frames|{stem}"),
            Destination::Movie { .. } => format!("movie|{}", self.fps),
            Destination::Image { .. } => "image".to_string(),
            Destination::Figure { .. } => "figure".to_string(),
            Destination::Lineage { .. } => "lineage".to_string(),
            Destination::Chart { .. } => "chart".to_string(),
            Destination::Picture => "picture".to_string(),
        };
        let mut text = format!(
            "{}|{}|{}|{}|{}|{}|{}|{:?}",
            kind,
            self.size.width(),
            self.size.height(),
            self.transparent,
            self.fps,
            self.samples,
            self.convention.name(),
            self.region
        );
        if let Some(fingerprint) = &self.fingerprint {
            text.push('|');
            text.push_str(fingerprint);
        }
        for pose in &self.poses {
            text.push_str(&format!("|{}|{:?}", pose.time, pose.camera));
        }
        let digest = grana_file::sha256_bytes(text.as_bytes());
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

pub(crate) struct Needed {
    pub detail: grana_render::Detail,
    pub levels: Vec<usize>,
}

pub(crate) fn residency(plan: &Plan, pyramid: &Pyramid, volume: bool) -> Result<Needed, Fault> {
    if plan.poses.is_empty() {
        return Err(Fault::PoseMissing);
    }
    let movie = matches!(plan.destination, Destination::Movie { .. });
    assert!(
        !movie || plan.size.height().is_multiple_of(2) && plan.size.width().is_multiple_of(2),
        "a movie frame holds an even number of pixels"
    );
    if !volume {
        return Ok(Needed {
            detail: grana_render::Detail::new(pyramid.level_count() - 1, 0),
            levels: Vec::new(),
        });
    }
    let size = plan.size.to_array();
    let mut detail = grana_render::Detail::new(pyramid.level_count() - 1, 0);
    let mut levels = Vec::with_capacity(plan.poses.len());
    for pose in &plan.poses {
        let camera = camera(&pose.camera);
        let held = grana_render::residency(pyramid, &camera, size, plan.region);
        detail.absorb(held.detail());
        levels.push(held.detail().level());
    }
    Ok(Needed { detail, levels })
}

pub(crate) fn fitted(plan: &Plan, pyramid: &Pyramid, capacity: usize) -> Result<Needed, Fault> {
    let size = plan.size.to_array();
    let coarsest = pyramid.level_count() - 1;
    let mut detail = grana_render::Detail::new(coarsest, 0);
    let mut levels = Vec::with_capacity(plan.poses.len());
    for pose in &plan.poses {
        let camera = camera(&pose.camera);
        let held = grana_render::fitted(pyramid, &camera, size, plan.region, capacity).ok_or_else(
            || Fault::ExportResidency {
                width: size[0],
                height: size[1],
                bricks: grana_render::count(pyramid, &camera, size, plan.region, coarsest),
                level: coarsest,
                capacity,
            },
        )?;
        detail.absorb(held);
        levels.push(held.level());
    }
    Ok(Needed { detail, levels })
}

pub(crate) fn validate(plan: &Plan) -> Result<(), Fault> {
    if plan.poses.is_empty() {
        return Err(Fault::PoseMissing);
    }
    if matches!(
        plan.destination,
        Destination::Image { .. } | Destination::Picture
    ) && plan.poses.len() != 1
    {
        return Err(Fault::ImageOneFrame);
    }
    if matches!(plan.destination, Destination::Lineage { .. }) {
        if plan.poses.len() != 1 {
            return Err(Fault::LineageOneFrame);
        }
        if plan.transparent {
            return Err(Fault::LineageBackdrop);
        }
    }
    if let Destination::Chart { path, .. } = &plan.destination {
        if plan.poses.len() != 1 {
            return Err(Fault::ChartOneFrame);
        }
        if plan.transparent {
            return Err(Fault::ChartBackdrop);
        }
        if grana_page::Format::of(path).is_none() {
            return Err(grana_page::Format::fault(path));
        }
    }
    if let Destination::Movie { path } = &plan.destination {
        let format = grana_video::Format::required(path, plan.transparent)
            .map_err(|error| Fault::external(error.to_string()))?;
        let expected = format.planned_bytes(plan.size.to_array(), plan.fps, plan.poses.len());
        grana_file::require(path, expected).map_err(|error| Fault::external(error.to_string()))?;
    }
    let wide = match &plan.destination {
        Destination::Image { path } => still(path)? == Still::Tiff,
        Destination::Figure { .. } => true,
        Destination::Lineage { .. }
        | Destination::Chart { .. }
        | Destination::Movie { .. }
        | Destination::Sequence { .. }
        | Destination::Frames { .. }
        | Destination::Picture => false,
    };
    if wide {
        let size = plan.size.to_array();
        let bytes = grana_render::picture_bytes(size);
        if bytes > WIDE_CEILING {
            return Err(Fault::TextureMemory {
                width: size[0],
                height: size[1],
                gibibytes: (WIDE_CEILING >> 30) as u32,
            });
        }
    }
    Ok(())
}

pub(crate) fn detail_lens(poses: &[Pose], height: u32) -> Option<(Camera, u32)> {
    let mut best: Option<(Camera, u32, f32)> = None;
    for pose in poses {
        let height = height.max(1);
        let camera = camera(&pose.camera);
        let scale = camera.pixels_per_world(height);
        if best.as_ref().is_none_or(|(_, _, held)| scale > *held) {
            best = Some((camera, height, scale));
        }
    }
    best.map(|(camera, height, _)| (camera, height))
}

pub(crate) fn camera(state: &CameraState) -> Camera {
    let mut camera = Camera::new(35.0);
    camera.restore(*state);
    camera
}

pub fn name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("the export")
        .to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Still {
    Png,
    Tiff,
}

pub(crate) fn still(path: &Path) -> Result<Still, Fault> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("png") => Ok(Still::Png),
        Some("tif" | "tiff") => Ok(Still::Tiff),
        other => Err(Fault::StillFormat {
            path: other.unwrap_or("a nameless file").to_string(),
        }),
    }
}
