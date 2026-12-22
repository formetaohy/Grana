use std::path::{Path, PathBuf};

use glam::Vec3;
use grana_base::sync::Cancel;
use grana_core::{
    Calibration, Extent, Illumination, Intensity, Level, NoData, Region, VoxelData, VoxelFormat,
    VoxelSemantics,
};
use grana_format::archive::{Block, Channel as WriteChannel, Fill, Format, ImageSpec};
use grana_scene::ObjectSet;
use grana_warp::Warps;

use grana_base::fault::Fault;

use crate::channels::Channels;

const LABEL_LIMIT: usize = u32::MAX as usize;

pub struct Crop {
    pub levels: Vec<Level>,
    pub origins: Vec<[u32; 3]>,
}

pub fn cropped_levels(region: Region, levels: &[Level]) -> Result<Crop, Fault> {
    let mut cropped = Vec::with_capacity(levels.len());
    let mut origins = Vec::with_capacity(levels.len());
    for (index, level) in levels.iter().enumerate() {
        let ranges = region
            .voxel_range(*level)
            .ok_or(Fault::LevelOverlap { level: index })?;
        let start = [ranges[0].start, ranges[1].start, ranges[2].start];
        let extent = Extent::new(
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        );
        let origin = (Vec3::from(level.origin())
            + level.basis().matrix()
                * Vec3::new(start[0] as f32, start[1] as f32, start[2] as f32))
        .to_array();
        cropped.push(Level::placed(extent, level.basis(), origin));
        origins.push(start);
    }
    Ok(Crop {
        levels: cropped,
        origins,
    })
}

pub struct ChannelLayer {
    pub index: usize,
    pub name: String,
    pub tint: [f32; 3],
    pub data: Intensity,
    pub window: Intensity,
    pub background: f32,
    pub color_table: Option<grana_core::ColorTable>,
    pub illumination: Option<Illumination>,
    pub appearance: Option<grana_core::Appearance>,
    pub no_data: NoData,
    pub semantics: VoxelSemantics,
}

impl ChannelLayer {
    pub fn of(scene: &grana_scene::Scene) -> Vec<Self> {
        scene
            .channels
            .iter()
            .enumerate()
            .map(|(index, channel)| {
                let info = &scene.dataset.channels()[index];
                Self {
                    index,
                    name: info.name().to_string(),
                    tint: channel.tint(),
                    data: info.intensity(),
                    window: display_window(channel.window, info.intensity(), info.format()),
                    background: info.statistics().background(),
                    color_table: info.color_table().cloned(),
                    illumination: info.illumination(),
                    appearance: Some(channel.appearance()),
                    no_data: info.fill(),
                    semantics: info.semantics(),
                }
            })
            .collect()
    }
}

fn display_window(window: Intensity, data: Intensity, format: VoxelFormat) -> Intensity {
    if window.span() > 0.0 {
        return window;
    }
    if data.span() > 0.0 {
        return data;
    }
    Intensity::new(0.0, format.display_maximum())
}

pub struct LabelLayer {
    name: String,
    frames: Vec<u32>,
    color: [f32; 3],
    opacity: f32,
    labeling: crate::label::Labeling,
}

impl LabelLayer {
    pub fn of(set: &ObjectSet, levels: &[Level]) -> Result<Option<Self>, Fault> {
        let frames = (0..set.frame_count())
            .filter(|time| set.frame_stamp(*time).is_some())
            .collect::<Vec<_>>();
        let labels = frames
            .iter()
            .map(|time| set.object_count(*time))
            .max()
            .unwrap_or(0);
        if labels == 0 {
            return Ok(None);
        }
        if labels > LABEL_LIMIT {
            return Err(Fault::LabelLimit {
                name: set.name().to_string(),
                labels,
                limit: LABEL_LIMIT as u32,
            });
        }
        let mut any_visible = false;
        for time in 0..set.frame_count() {
            for index in 0..set.object_count(time) {
                if set.visible_object(time, index)? {
                    any_visible = true;
                    break;
                }
            }
            if any_visible {
                break;
            }
        }
        if !any_visible {
            return Ok(None);
        }
        Ok(Some(Self {
            name: grana_scene::slug(set.name()),
            frames,
            color: set.color(),
            opacity: set.opacity(),
            labeling: crate::label::Labeling::new(
                set.source(),
                labels,
                levels.to_vec(),
                set.name().to_string(),
            ),
        }))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn frames(&self) -> &[u32] {
        &self.frames
    }

    pub fn labels(&self) -> usize {
        self.labeling.labels()
    }

    pub fn color(&self) -> [f32; 3] {
        self.color
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn properties(&self) -> Vec<(u32, String)> {
        self.labeling.properties()
    }

    pub fn fill(
        &self,
        level: usize,
        time: u32,
        origin: [u32; 3],
        extent: [u32; 3],
        data: &mut [u32],
    ) -> Result<(), Fault> {
        self.labeling.fill(level, time, origin, extent, data)
    }
}

pub struct DatasetSpec {
    pub path: PathBuf,
    pub name: String,
    pub channels: Vec<ChannelLayer>,
    pub levels: Vec<Level>,
    pub origins: Vec<[u32; 3]>,
    pub placement: [f32; 3],
    pub frames: u32,
    pub interval: f32,
    pub calibration: Calibration,
    pub orientations: [Option<grana_core::Orientation>; 3],
    pub drift: Vec<Warps>,
    pub labels: Vec<LabelLayer>,
}

pub struct Summary {
    path: PathBuf,
    channels: usize,
    labels: usize,
    frames: u32,
    levels: usize,
    cropped: bool,
}

impl Summary {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn labels(&self) -> usize {
        self.labels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn cropped(&self) -> bool {
        self.cropped
    }
}

pub fn write_dataset(
    spec: DatasetSpec,
    channels: &Channels,
    cancel: &Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Summary, Fault> {
    let DatasetSpec {
        path,
        name,
        channels: layers,
        levels,
        origins,
        placement,
        frames,
        interval,
        calibration,
        orientations,
        drift,
        labels,
    } = spec;
    if layers.is_empty() {
        return Err(Fault::NoChannelExport);
    }
    if levels.is_empty() {
        return Err(Fault::NoStoredLevel);
    }
    assert_eq!(
        origins.len(),
        levels.len(),
        "every exported level names the voxel its crop starts at"
    );
    assert_eq!(
        drift.len(),
        frames as usize,
        "every exported frame names its drift warp"
    );
    let format = Format::of(&path).ok_or_else(|| Fault::ArchiveExtension {
        path: path.display().to_string(),
    })?;
    if format == Format::Tiff && !labels.is_empty() {
        return Err(Fault::TiffLabels {
            labels: labels.len(),
        });
    }
    let (levels, origins) = match format {
        Format::Zarr => (levels, origins),
        Format::Tiff => {
            let depth = levels[0].extent().z();
            if let Some(index) = levels.iter().position(|level| level.extent().z() != depth) {
                return Err(Fault::TiffDepth {
                    level: index,
                    planes: levels[index].extent().z(),
                    depth,
                });
            }
            (levels, origins)
        }
    };
    let sample = sample_of(channels, &layers)?;
    let fills = layers
        .iter()
        .map(|layer| match layer.no_data.format() == sample {
            true => layer.no_data,
            false => NoData::of(sample, layer.no_data.value()),
        })
        .collect::<Vec<_>>();
    let common = common_fill(sample, &fills);
    let write_channels = layers
        .iter()
        .map(|layer| WriteChannel {
            name: &layer.name,
            tint: layer.tint,
            data: layer.data,
            window: layer.window,
            background: layer.background,
            color_table: layer
                .color_table
                .as_ref()
                .filter(|_| sample == VoxelFormat::U8),
            illumination: layer.illumination,
            appearance: layer.appearance.as_ref(),
            no_data: common,
            semantics: layer.semantics,
        })
        .collect::<Vec<_>>();
    let fill = |block: Block| -> Result<VoxelData, String> {
        if cancel.cancelled() {
            return Err(Fault::Cancelled.to_string());
        }
        let index = layers
            .get(block.channel)
            .map(|layer| layer.index)
            .ok_or_else(|| {
                Fault::ExportChannel {
                    channel: block.channel,
                }
                .to_string()
            })?;
        let base = origins
            .get(block.level)
            .ok_or_else(|| Fault::ExportLevel { level: block.level }.to_string())?;
        let start = [
            block.origin[0] + base[0],
            block.origin[1] + base[1],
            block.origin[2] + base[2],
        ];
        let ranges = [
            start[0]..start[0] + block.extent[0],
            start[1]..start[1] + block.extent[1],
            start[2]..start[2] + block.extent[2],
        ];
        let warps = drift[block.frame as usize].clone();
        channels
            .read_region(block.frame, block.level, index, &ranges, &warps, cancel)
            .map_err(|error| error.to_string())
    };
    let mut image_total = 0usize;
    let mut image_progress = |done: usize, total: usize| {
        image_total = total;
        progress(done, total);
    };
    let mut image = ImageSpec {
        name: &name,
        channels: &write_channels,
        levels: &levels,
        placement,
        frames,
        interval: Some(interval),
        sample,
        calibration,
        orientations,
        fill: Fill::EveryLevel(&fill),
        cancel,
        progress: &mut image_progress,
        sidecar: None,
        metadata: &[],
    };
    let mut written = 0usize;
    match format {
        Format::Zarr => {
            let expected = grana_format::zarr::image_space(&levels, frames, layers.len(), sample)
                + labels
                    .iter()
                    .map(|layer| {
                        grana_format::zarr::label_space(
                            &levels,
                            layer.frames().len(),
                            layer.labels(),
                        )
                    })
                    .sum::<u64>();
            let mut archive = grana_format::zarr::Archive::create(&path, expected)
                .map_err(|error| Fault::external(error.to_string()))?;
            archive
                .image(&mut image)
                .map_err(|error| Fault::external(error.to_string()))?;
            let mut base = image_total;
            for layer in labels {
                let label_name = layer.name().to_string();
                let frames = layer.frames().to_vec();
                let count = layer.labels();
                let color = layer.color();
                let opacity = layer.opacity();
                let properties = layer.properties();
                let fill = |level: usize,
                            time: u32,
                            origin: [u32; 3],
                            extent: [u32; 3],
                            data: &mut [u32]| {
                    if cancel.cancelled() {
                        return Err(Fault::Cancelled.to_string());
                    }
                    layer
                        .fill(level, time, origin, extent, data)
                        .map_err(|fault| fault.to_string())
                };
                let mut total = 0usize;
                let mut label_progress = |done: usize, total_seen: usize| {
                    total = total_seen;
                    progress(base + done, base + total_seen);
                };
                archive
                    .labels(
                        "/",
                        grana_format::zarr::LabelSpec {
                            name: &label_name,
                            frames: &frames,
                            labels: count,
                            color,
                            opacity,
                            properties: &properties,
                            fill: &fill,
                            cancel,
                            progress: &mut label_progress,
                        },
                    )
                    .map_err(|error| Fault::external(error.to_string()))?;
                base += total;
                written += 1;
            }
            archive
                .commit()
                .map_err(|error| Fault::external(error.to_string()))?;
        }
        Format::Tiff => {
            grana_format::tiff::write_archive(&path, &mut image)
                .map_err(|error| Fault::external(error.to_string()))?;
        }
    }
    Ok(Summary {
        path,
        channels: layers.len(),
        labels: written,
        frames,
        levels: levels.len(),
        cropped: origins.iter().any(|origin| *origin != [0, 0, 0]),
    })
}

fn common_fill(sample: VoxelFormat, fills: &[NoData]) -> NoData {
    let first = *fills
        .first()
        .expect("an exported image carries at least one channel");
    if fills.iter().all(|fill| fill.same(first)) {
        return first;
    }
    match sample {
        VoxelFormat::F32 | VoxelFormat::F64 => NoData::of(sample, f64::NAN),
        _ => first,
    }
}

fn sample_of(channels: &Channels, layers: &[ChannelLayer]) -> Result<VoxelFormat, Fault> {
    let mut sample: Option<VoxelFormat> = None;
    for layer in layers {
        let format = channels
            .pyramid()
            .channels()
            .get(layer.index)
            .ok_or(Fault::ExportChannel {
                channel: layer.index,
            })?
            .format();
        sample = Some(match sample {
            None => format,
            Some(held) => held.union(format).ok_or_else(|| Fault::VoxelTypes {
                held: format!("{held:?}"),
                format: format!("{format:?}"),
            })?,
        });
    }
    sample.ok_or(Fault::NoChannelExport)
}
