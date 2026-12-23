use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_base::fault::Fault;
use grana_base::sync::{Cancel, Mutex};
use grana_core::{Calibration, Level};
use grana_object::{LabelRaster, Shape, VoxelLabels};
use grana_scene::{ObjectSetId, ObjectSource, Scene};

const CACHED_FRAMES: usize = 4;

const LABEL_LIMIT: usize = u32::MAX as usize;

enum Destination {
    Dataset {
        path: PathBuf,
        group: String,
    },
    Archive {
        path: PathBuf,
        frames: u32,
        interval: f32,
        calibration: Calibration,
        placement: [f32; 3],
    },
}

pub struct Job {
    destination: Destination,
    name: String,
    frames: Vec<u32>,
    labels: usize,
    color: [f32; 3],
    opacity: f32,
    objects: ObjectSource,
    levels: Vec<Level>,
    title: String,
}

pub fn prepare(
    scene: &Scene,
    set: ObjectSetId,
    path: Option<PathBuf>,
    group: &str,
) -> Result<Job, Fault> {
    if scene.dataset.origin() != grana_scene::Origin::Zarr {
        return Err(Fault::LabelLocal);
    }
    let path = path.ok_or(Fault::LabelNoZarr)?;
    prepare_job(
        scene,
        set,
        Destination::Dataset {
            path,
            group: grana_format::zarr::group_path(Path::new(group)),
        },
    )
}

pub fn prepare_archive(scene: &Scene, set: ObjectSetId, path: PathBuf) -> Result<Job, Fault> {
    let pyramid = scene.dataset.pyramid();
    prepare_job(
        scene,
        set,
        Destination::Archive {
            path,
            frames: scene.frame_count(),
            interval: scene.dataset.frame_interval(),
            calibration: pyramid.calibration(),
            placement: pyramid.placement(),
        },
    )
}

fn prepare_job(scene: &Scene, set: ObjectSetId, destination: Destination) -> Result<Job, Fault> {
    let object = scene.objects.get(set).ok_or(Fault::SetLeft)?;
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
    Ok(Job {
        destination,
        name: grana_scene::slug(object.name()),
        frames,
        labels,
        color: object.color(),
        opacity: object.opacity(),
        objects: object.source(),
        levels,
        title: object.name().to_string(),
    })
}

impl Job {
    pub fn write(
        self,
        cancel: &Cancel,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<grana_format::zarr::Written, Fault> {
        let Job {
            destination,
            name,
            frames,
            labels,
            color,
            opacity,
            objects,
            levels,
            title,
        } = self;
        let labeling = Labeling::new(objects, labels, levels.clone(), title);
        let properties = labeling.properties();
        let fill =
            |level: usize, time: u32, origin: [u32; 3], extent: [u32; 3], data: &mut [u32]| {
                if cancel.cancelled() {
                    return Err(Fault::Cancelled.to_string());
                }
                labeling
                    .fill(level, time, origin, extent, data)
                    .map_err(|fault| fault.to_string())
            };
        let label = grana_format::zarr::LabelSpec {
            name: &name,
            frames: &frames,
            labels,
            color,
            opacity,
            properties: &properties,
            fill: &fill,
            cancel,
            progress,
        };
        match destination {
            Destination::Dataset { path, group } => {
                grana_format::zarr::write_group_labels(&path, &group, label)
            }
            Destination::Archive {
                path,
                frames,
                interval,
                calibration,
                placement,
            } => grana_format::zarr::write_label_archive(
                &path,
                grana_format::zarr::LabelArchiveSpec {
                    levels: &levels,
                    frames,
                    interval,
                    calibration,
                    placement,
                    label,
                },
            ),
        }
        .map_err(|error| Fault::external(error.to_string()))
    }
}

struct FrameShape {
    shape: Shape,
    labels: Option<Arc<VoxelLabels>>,
    assign: Vec<u32>,
}

pub struct Labeling {
    source: ObjectSource,
    labels: usize,
    levels: Vec<Level>,
    title: String,
    frames: Mutex<Vec<(u32, Arc<FrameShape>)>>,
}

impl Labeling {
    pub fn new(source: ObjectSource, labels: usize, levels: Vec<Level>, title: String) -> Self {
        assert!(labels > 0, "a label raster holds at least one label");
        assert!(
            u32::try_from(labels).is_ok(),
            "a label raster numbers at most {} labels",
            u32::MAX
        );
        assert!(
            !levels.is_empty(),
            "a label raster names a stored resolution level"
        );
        Self {
            source,
            labels,
            levels,
            title,
            frames: Mutex::new(Vec::new()),
        }
    }

    pub fn labels(&self) -> usize {
        self.labels
    }

    pub fn properties(&self) -> Vec<(u32, String)> {
        (1..=self.labels)
            .map(|label| {
                let number =
                    u32::try_from(label).expect("a label raster numbers its labels within a u32");
                (number, format!("{} {label}", self.title))
            })
            .collect()
    }

    pub fn fill(
        &self,
        level: usize,
        time: u32,
        origin: [u32; 3],
        extent: [u32; 3],
        data: &mut [u32],
    ) -> Result<(), Fault> {
        let held = self.frame(time)?;
        let info = self.levels.get(level).copied().ok_or(Fault::LabelLevel)?;
        let rendered = match &held.labels {
            Some(labels) if labels.level() == level => labels.render(origin, extent, &held.assign),
            _ => {
                let raster = LabelRaster::new(&held.shape, info);
                raster.render_visible_with(
                    None,
                    &|slot| held.assign[slot],
                    origin[0]..origin[0] + extent[0],
                    origin[1]..origin[1] + extent[1],
                    origin[2]..origin[2] + extent[2],
                )
            }
        };
        data.copy_from_slice(&rendered);
        Ok(())
    }

    fn frame(&self, time: u32) -> Result<Arc<FrameShape>, Fault> {
        let mut frames = self.frames.lock_or_reset(|frames| frames.clear());
        if let Some((_, held)) = frames.iter().find(|(frame, _)| *frame == time) {
            return Ok(Arc::clone(held));
        }
        let held_frame = self.source.frame(time)?;
        let Some(frame) = held_frame else {
            return Err(Fault::LabelFrameEmpty { time });
        };
        let visible = (0..frame.object_count())
            .map(|index| self.source.visible_object(time, index))
            .collect::<Result<Vec<_>, grana_base::fault::Fault>>()?;
        let assign = visible
            .iter()
            .enumerate()
            .map(|(slot, kept)| {
                if *kept {
                    u32::try_from(slot + 1).expect("a label index fits u32")
                } else {
                    0
                }
            })
            .collect();
        let labels = frame.label_map().cloned();
        let shape = frame
            .shape()
            .map_err(|error| Fault::external(error.to_string()))?;
        let held = Arc::new(FrameShape {
            shape,
            labels,
            assign,
        });
        if frames.len() == CACHED_FRAMES {
            frames.remove(0);
        }
        frames.push((time, Arc::clone(&held)));
        Ok(held)
    }
}
