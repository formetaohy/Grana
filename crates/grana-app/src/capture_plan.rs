use std::path::PathBuf;

use grana_animation::Timeline;
use grana_display::{CameraState, OutputSize};
use grana_offline::{Plan, Pose};
use grana_volume::Region;

pub(crate) fn image(
    path: PathBuf,
    size: OutputSize,
    transparent: bool,
    time: u32,
    camera: CameraState,
    region: Region,
) -> Plan {
    Plan::image(path, size, transparent, Pose { time, camera }, region)
}

pub(crate) fn figure(
    path: PathBuf,
    size: OutputSize,
    transparent: bool,
    time: u32,
    camera: CameraState,
    region: Region,
) -> Plan {
    Plan::figure(path, size, transparent, Pose { time, camera }, region)
}

pub(crate) fn movie(
    path: PathBuf,
    size: OutputSize,
    transparent: bool,
    timeline: &Timeline,
    region: Region,
) -> Option<Plan> {
    let poses = grana_offline::poses(timeline);
    (!poses.is_empty()).then(|| Plan::movie(path, size, transparent, poses, timeline.fps(), region))
}

pub(crate) fn sequence(
    directory: PathBuf,
    stem: String,
    size: OutputSize,
    transparent: bool,
    frames: u32,
    camera: CameraState,
    region: Region,
) -> Option<Plan> {
    (frames > 0).then(|| {
        let poses = (0..frames).map(|time| Pose { time, camera }).collect();
        Plan::sequence(directory, stem, size, transparent, poses, region)
    })
}
