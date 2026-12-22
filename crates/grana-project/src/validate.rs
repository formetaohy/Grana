use std::path::Path;

use grana_base::sync::Cancel;
use grana_core::Calibration;
use grana_store::{SPILL_BUDGET, SpillStore};

use crate::error::Error;
use crate::project::{Project, Source, is_project};

#[derive(Clone, Debug, PartialEq)]
pub struct Validation {
    extent: [u32; 3],
    spacing: [f32; 3],
    calibration: Calibration,
    frame_interval: f32,
    frames: u32,
    sets: usize,
    objects: usize,
    tracks: usize,
    localizations: usize,
    views: usize,
    source: String,
    fingerprint: String,
}

impl Validation {
    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn spacing(&self) -> [f32; 3] {
        self.spacing
    }

    pub fn calibration(&self) -> Calibration {
        self.calibration
    }

    pub fn frame_interval(&self) -> f32 {
        self.frame_interval
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn sets(&self) -> usize {
        self.sets
    }

    pub fn objects(&self) -> usize {
        self.objects
    }

    pub fn tracks(&self) -> usize {
        self.tracks
    }

    pub fn localizations(&self) -> usize {
        self.localizations
    }

    pub fn views(&self) -> usize {
        self.views
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

pub fn validate(path: &Path) -> Result<Validation, Error> {
    if !is_project(path) {
        return Err(Error::Format {
            path: path.to_path_buf(),
            detail: "the file does not carry the .grana project extension".to_string(),
        });
    }
    let store = SpillStore::temporary(SPILL_BUDGET).map_err(|error| Error::Read {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    let cancel = Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    let project = Project::read(path, store, &cancel, &mut progress)?;
    summarize(&project).map_err(|detail| Error::Format {
        path: path.to_path_buf(),
        detail,
    })
}

fn summarize(project: &Project) -> Result<Validation, String> {
    let shape = &project.shape;
    if shape.extent.contains(&0) {
        return Err(format!(
            "the project extent {}x{}x{} holds an empty axis",
            shape.extent[0], shape.extent[1], shape.extent[2]
        ));
    }
    if shape
        .spacing
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(format!(
            "the project spacing {:?} is not finite and positive",
            shape.spacing
        ));
    }
    if !shape.frame_interval.is_finite() || shape.frame_interval <= 0.0 {
        return Err(format!(
            "the project frame interval {} is not a finite positive duration",
            shape.frame_interval
        ));
    }
    if !shape.calibration.measured() && shape.spacing != [1.0, 1.0, 1.0] {
        return Err(format!(
            "the project carries uncalibrated voxel spacing {:?} instead of unit voxels",
            shape.spacing
        ));
    }
    project
        .scene
        .check()
        .map_err(|fault| format!("the project scene is inconsistent: {}", fault.detail()))?;
    let ids: Vec<u64> = project.scene.sets().iter().map(|set| set.id()).collect();
    if let Some(set) = project.measure.set
        && !ids.contains(&set)
    {
        return Err(format!(
            "the project measure names the missing object set {set}"
        ));
    }
    if let Some(set) = project.measure.target
        && !ids.contains(&set)
    {
        return Err(format!(
            "the project measure target names the missing object set {set}"
        ));
    }
    let camera = &project.view.camera;
    let finite_camera = camera.pivot.iter().all(|value| value.is_finite())
        && [
            camera.yaw,
            camera.pitch,
            camera.distance,
            camera.fov_y,
            camera.aperture,
            camera.focus,
        ]
        .iter()
        .all(|value| value.is_finite());
    if !finite_camera {
        return Err("the project view camera holds a non-finite value".to_string());
    }
    if project.view.timeline.fps() == 0 {
        return Err("the project timeline plays zero frames per second".to_string());
    }
    let mut frames: Option<usize> = None;
    let mut objects = 0usize;
    let mut tracks = 0usize;
    for set in project.scene.sets() {
        let count = set.frames().len();
        if let Some(known) = frames {
            if known != count {
                return Err(format!(
                    "the project object set {} carries {count} frames and another set carries {known}",
                    set.name()
                ));
            }
        } else {
            frames = Some(count);
        }
        for frame in set.frames().iter().flatten() {
            objects += frame.objects();
        }
        if let Some(held) = set.tracks() {
            tracks += held.len();
        }
    }
    let frames = frames.unwrap_or(0);
    if frames > 0 && u32::try_from(frames).is_err() {
        return Err("the project frame count is outside the supported range".to_string());
    }
    let source = match &project.source {
        Source::Synthetic { name } => format!("synthetic:{name}"),
        Source::File { name, path, .. } => format!("file:{name} ({})", path.display()),
        Source::Remote { name, url, .. } => format!("remote:{name} ({url})"),
    };
    Ok(Validation {
        extent: shape.extent,
        spacing: shape.spacing,
        calibration: shape.calibration,
        frame_interval: shape.frame_interval,
        frames: u32::try_from(frames).unwrap_or(0),
        sets: project.scene.sets().len(),
        objects,
        tracks,
        localizations: project.localizations.len(),
        views: project.views.len(),
        source,
        fingerprint: project.fingerprint.hex(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Export, ViewState};
    use grana_core::{
        ChannelInfo, Extent, Fingerprint, Intensity, Level, Pyramid, Spacing, Statistics,
        VoxelFormat,
    };
    use grana_display::Camera;
    use grana_scene::animation::Timeline;
    use grana_scene::{Dataset, Measure, Scene};

    #[test]
    fn project_validation_round_trips_shape_calibration_and_fingerprint() {
        let path = std::env::temp_dir().join(format!(
            "grana-project-validate-{}.grana",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let pyramid = Pyramid::new(
            vec![Level::new(
                Extent::new(2, 2, 1),
                Spacing::new(0.5, 0.5, 1.0),
            )],
            1,
            vec![ChannelInfo::new(
                "Channel 1",
                [1.0, 1.0, 1.0],
                Statistics::of(Intensity::new(0.0, 255.0), 256),
                VoxelFormat::U8,
            )],
            1,
            1.0,
            Calibration::Declared,
        );
        let scene = Scene::new(Dataset::synthetic("synthetic", pyramid));
        let measure = Measure::new();
        let camera = Camera::new(35.0);
        let view = ViewState {
            camera: camera.state(),
            timeline: Timeline::default(),
            export: Export::NATIVE,
        };
        let fingerprint = Fingerprint::new([7; 32]);
        let project = Project::capture(
            &scene,
            &measure,
            Source::Synthetic {
                name: "synthetic".to_string(),
            },
            view,
            Vec::new(),
            Vec::new(),
            fingerprint,
        );
        let cancel = Cancel::new();
        let mut progress = |_: usize, _: usize| {};
        project.write(&path, &cancel, &mut progress).unwrap();
        let validation = validate(&path).unwrap();
        assert_eq!(validation.extent(), [2, 2, 1]);
        assert_eq!(validation.spacing(), [0.5, 0.5, 1.0]);
        assert_eq!(validation.calibration(), Calibration::Declared);
        assert_eq!(validation.frame_interval(), 1.0);
        assert_eq!(validation.sets(), 0);
        assert_eq!(validation.fingerprint(), fingerprint.hex());
        let _ = std::fs::remove_file(&path);
    }
}
