use std::path::Path;

use rayon::prelude::*;

use crate::zarr::Error;
use crate::zarr::image::Image;
use crate::zarr::root::Root;
use crate::zarr::{collection, consolidate, hcs, spatial};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    OmeZarr,
    SpatialData,
    Array,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::OmeZarr => "ome-zarr",
            Self::SpatialData => "spatialdata",
            Self::Array => "zarr-array",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Validation {
    kind: Kind,
    version: String,
    series: usize,
    levels: usize,
    extent: [u32; 3],
    spacing: [f32; 3],
    orientation: [Option<&'static str>; 3],
    calibration: &'static str,
    frame_interval: f32,
    channels: usize,
    frames: u32,
    images: usize,
    labels: usize,
    shapes: usize,
    points: usize,
    tables: usize,
    consolidated: bool,
    systems: usize,
    transforms: usize,
    scene: Option<crate::zarr::SceneInfo>,
    notices: Vec<String>,
}

impl Validation {
    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn series(&self) -> usize {
        self.series
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn extent(&self) -> [u32; 3] {
        self.extent
    }

    pub fn spacing(&self) -> [f32; 3] {
        self.spacing
    }

    pub fn orientation(&self) -> [Option<&'static str>; 3] {
        self.orientation
    }

    pub fn calibration(&self) -> &'static str {
        self.calibration
    }

    pub fn frame_interval(&self) -> f32 {
        self.frame_interval
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn images(&self) -> usize {
        self.images
    }

    pub fn labels(&self) -> usize {
        self.labels
    }

    pub fn shapes(&self) -> usize {
        self.shapes
    }

    pub fn points(&self) -> usize {
        self.points
    }

    pub fn tables(&self) -> usize {
        self.tables
    }

    pub fn consolidated(&self) -> bool {
        self.consolidated
    }

    pub fn systems(&self) -> usize {
        self.systems
    }

    pub fn transforms(&self) -> usize {
        self.transforms
    }

    pub fn scene(&self) -> Option<&crate::zarr::SceneInfo> {
        self.scene.as_ref()
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }
}

pub fn calibration_name(calibration: grana_core::Calibration) -> &'static str {
    match calibration {
        grana_core::Calibration::Recorded => "recorded",
        grana_core::Calibration::Inferred => "inferred",
        grana_core::Calibration::Assumed => "assumed",
        grana_core::Calibration::Declared => "declared",
        grana_core::Calibration::Uncalibrated => "uncalibrated",
    }
}

struct ImageSummary {
    version: String,
    levels: usize,
    extent: [u32; 3],
    spacing: [f32; 3],
    orientation: [Option<&'static str>; 3],
    calibration: &'static str,
    frame_interval: f32,
    channels: usize,
    frames: u32,
    systems: usize,
    transforms: usize,
}

impl ImageSummary {
    fn empty(version: &str) -> Self {
        Self {
            version: version.to_string(),
            levels: 0,
            extent: [0; 3],
            spacing: [0.0; 3],
            orientation: [None; 3],
            calibration: calibration_name(grana_core::Calibration::Uncalibrated),
            frame_interval: 0.0,
            channels: 0,
            frames: 0,
            systems: 0,
            transforms: 0,
        }
    }
}

fn summarize(image: &Image, tag: &str) -> Result<ImageSummary, Error> {
    validate_metadata_consistency(image, tag)?;
    let pyramid = image.pyramid();
    let levels = pyramid.level_count();
    if levels == 0 {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: "the image lists no resolution levels".to_string(),
        });
    }
    let finest = pyramid.level(0);
    let extent = finest.extent();
    let spacing = finest.spacing();
    let spacing_values = [spacing.x(), spacing.y(), spacing.z()];
    if spacing_values
        .iter()
        .any(|value| !value.is_finite() || *value <= 0.0)
    {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: format!("the voxel spacing {spacing_values:?} is not finite and positive"),
        });
    }
    let interval = pyramid.frame_interval();
    if !interval.is_finite() || interval <= 0.0 {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: format!("the frame interval {interval} is not a finite positive duration"),
        });
    }
    let mut previous_extent = extent;
    let mut previous_spacing = spacing;
    for index in 1..levels {
        let level = pyramid.level(index);
        let coarse = level.extent();
        let step = level.spacing();
        if coarse.x() > previous_extent.x()
            || coarse.y() > previous_extent.y()
            || coarse.z() > previous_extent.z()
        {
            return Err(Error::Metadata {
                path: tag.to_string(),
                detail: format!(
                    "resolution level {index} is larger than the finer level before it"
                ),
            });
        }
        if step.x() < previous_spacing.x()
            || step.y() < previous_spacing.y()
            || step.z() < previous_spacing.z()
        {
            return Err(Error::Metadata {
                path: tag.to_string(),
                detail: format!(
                    "resolution level {index} carries finer voxels than the level before it"
                ),
            });
        }
        previous_extent = coarse;
        previous_spacing = step;
    }
    let orientation = pyramid
        .orientations()
        .map(|value| value.map(grana_core::Orientation::name));
    if image.name().trim().is_empty() {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: "the image carries an empty name".to_string(),
        });
    }
    Ok(ImageSummary {
        version: image.version().unwrap_or("0.5").to_string(),
        levels,
        extent: [extent.x(), extent.y(), extent.z()],
        spacing: spacing_values,
        orientation,
        calibration: calibration_name(pyramid.calibration()),
        frame_interval: interval,
        channels: pyramid.channel_count(),
        frames: pyramid.frame_count(),
        systems: image.systems().len(),
        transforms: image.transforms(),
    })
}

fn validate_metadata_consistency(image: &Image, tag: &str) -> Result<(), Error> {
    if !image.calibration_declared() || image.version() == Some("0.5-dev-spatialdata") {
        return Ok(());
    }
    let measured = image.pyramid().calibration().measured();
    let units = image
        .axes()
        .iter()
        .filter(|axis| axis.kind() == crate::zarr::metadata::AxisKind::Space)
        .map(|axis| axis.unit().is_some())
        .collect::<Vec<_>>();
    if measured && units.iter().any(|unit| !unit) {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: "the calibration annotation declares measured spacing but a spatial axis carries no unit".to_string(),
        });
    }
    if !measured && units.iter().any(|unit| *unit) {
        return Err(Error::Metadata {
            path: tag.to_string(),
            detail: "the calibration annotation declares uncalibrated spacing but a spatial axis carries a unit".to_string(),
        });
    }
    Ok(())
}

fn spatial_legacy(root: &Root) -> Error {
    Error::Unsupported {
        path: root.tag("/"),
        detail: "the SpatialData store uses a legacy storage format (container 0.1 or Zarr v2); re-export it with grana analyze as storage format 0.4.1 (container 0.2, Zarr v3)".to_string(),
    }
}

pub fn validate(path: &Path) -> Result<Validation, Error> {
    let root = Root::local(path)?;
    let consolidated = match root.path() {
        Some(local) if local.is_dir() => {
            consolidate::verify(local).map_err(|detail| Error::Metadata {
                path: root.tag("/"),
                detail,
            })?
        }
        _ => false,
    };
    validate_root(&root, consolidated, false, None)
}

pub fn validate_url(url: &str) -> Result<Validation, Error> {
    let root = Root::remote(url)?;
    validate_root(&root, false, false, None)
}

pub fn validate_group(path: &Path, group: &str) -> Result<Validation, Error> {
    let root = Root::local(path)?;
    let consolidated = match root.path() {
        Some(local) if local.is_dir() => {
            consolidate::verify(local).map_err(|detail| Error::Metadata {
                path: root.tag("/"),
                detail,
            })?
        }
        _ => false,
    };
    validate_root(&root, consolidated, false, Some(group))
}

pub fn validate_url_group(url: &str, group: &str) -> Result<Validation, Error> {
    let root = Root::remote(url)?;
    validate_root(&root, false, false, Some(group))
}

fn validate_root(
    root: &Root,
    consolidated: bool,
    measured: bool,
    group: Option<&str>,
) -> Result<Validation, Error> {
    if let Some(group) = group {
        return validate_selected(root, consolidated, measured, group);
    }
    match spatial::Container::of_root(root)? {
        Some(spatial::Container::Storage04 | spatial::Container::Storage05) => {
            return validate_spatial(root, consolidated, measured);
        }
        Some(spatial::Container::Legacy) => return Err(spatial_legacy(root)),
        None => {}
    }
    if spatial::legacy(root)? {
        return Err(spatial_legacy(root));
    }
    if let Some(format) = root.bare_format("/")? {
        let image = open_group_image(root.clone(), "/", measured)?;
        let mut summary = summarize(&image, &root.tag("/"))?;
        summary.version = format!("v{format}");
        return Ok(Validation {
            kind: Kind::Array,
            version: summary.version,
            series: 1,
            levels: summary.levels,
            extent: summary.extent,
            spacing: summary.spacing,
            orientation: summary.orientation,
            calibration: summary.calibration,
            frame_interval: summary.frame_interval,
            channels: summary.channels,
            frames: summary.frames,
            images: 1,
            labels: 0,
            shapes: 0,
            points: 0,
            tables: 0,
            consolidated,
            systems: 0,
            transforms: 0,
            scene: None,
            notices: Vec::new(),
        });
    }
    let label_names = crate::zarr::archive_names(root)?;
    if !label_names.is_empty() {
        return validate_labels(root, &label_names, consolidated, measured);
    }
    if hcs::kind(root)? == hcs::Kind::Plate {
        let plate = hcs::open(root)?;
        let summaries = root.parallel(plate.fields().len(), || {
            plate
                .fields()
                .par_iter()
                .map(|field| {
                    let image = open_group_image(root.clone(), field.path(), measured)?;
                    summarize(&image, &root.tag(field.path()))
                })
                .collect::<Result<Vec<_>, Error>>()
        })?;
        let summary = summaries
            .into_iter()
            .next()
            .ok_or_else(|| Error::Metadata {
                path: root.tag("/"),
                detail: "the plate lists no field image".to_string(),
            })?;
        return Ok(Validation {
            kind: Kind::OmeZarr,
            version: summary.version,
            series: plate.fields().len(),
            levels: summary.levels,
            extent: summary.extent,
            spacing: summary.spacing,
            orientation: summary.orientation,
            calibration: summary.calibration,
            frame_interval: summary.frame_interval,
            channels: summary.channels,
            frames: summary.frames,
            images: plate.fields().len(),
            labels: 0,
            shapes: 0,
            points: 0,
            tables: 0,
            consolidated,
            systems: summary.systems,
            transforms: summary.transforms,
            scene: None,
            notices: Vec::new(),
        });
    }
    if let Some(collection) = collection::collection(root)? {
        let summaries = root.parallel(collection.series().len(), || {
            collection
                .series()
                .par_iter()
                .map(|series| {
                    let image = open_group_image(root.clone(), series.path(), measured)?;
                    summarize(&image, &root.tag(series.path()))
                })
                .collect::<Result<Vec<_>, Error>>()
        })?;
        let summary = summaries
            .into_iter()
            .next()
            .ok_or_else(|| Error::Metadata {
                path: root.tag("/"),
                detail: "the collection lists no image series".to_string(),
            })?;
        return Ok(Validation {
            kind: Kind::OmeZarr,
            version: summary.version,
            series: collection.series().len(),
            levels: summary.levels,
            extent: summary.extent,
            spacing: summary.spacing,
            orientation: summary.orientation,
            calibration: summary.calibration,
            frame_interval: summary.frame_interval,
            channels: summary.channels,
            frames: summary.frames,
            images: collection.series().len(),
            labels: 0,
            shapes: 0,
            points: 0,
            tables: 0,
            consolidated,
            systems: summary.systems,
            transforms: summary.transforms,
            scene: None,
            notices: Vec::new(),
        });
    }
    let image = open_group_image(root.clone(), "/", measured)?;
    let summary = summarize(&image, &root.tag("/"))?;
    Ok(Validation {
        kind: Kind::OmeZarr,
        version: summary.version,
        series: 1,
        levels: summary.levels,
        extent: summary.extent,
        spacing: summary.spacing,
        orientation: summary.orientation,
        calibration: summary.calibration,
        frame_interval: summary.frame_interval,
        channels: summary.channels,
        frames: summary.frames,
        images: 1,
        labels: 0,
        shapes: 0,
        points: 0,
        tables: 0,
        consolidated,
        systems: summary.systems,
        transforms: summary.transforms,
        scene: image.scene_info(),
        notices: Vec::new(),
    })
}

fn validate_selected(
    root: &Root,
    consolidated: bool,
    measured: bool,
    group: &str,
) -> Result<Validation, Error> {
    let trimmed = group.trim_matches('/');
    if trimmed.is_empty() {
        return Err(Error::Metadata {
            path: root.tag("/"),
            detail: "the selected zarr group path is empty".to_string(),
        });
    }
    let path = format!("/{trimmed}");
    if let Some(format) = root.bare_format(trimmed)? {
        let image = open_group_image(root.clone(), &path, measured)?;
        let mut summary = summarize(&image, &root.tag(&path))?;
        summary.version = format!("v{format}");
        return Ok(Validation {
            kind: Kind::Array,
            version: summary.version,
            series: 1,
            levels: summary.levels,
            extent: summary.extent,
            spacing: summary.spacing,
            orientation: summary.orientation,
            calibration: summary.calibration,
            frame_interval: summary.frame_interval,
            channels: summary.channels,
            frames: summary.frames,
            images: 1,
            labels: 0,
            shapes: 0,
            points: 0,
            tables: 0,
            consolidated,
            systems: 0,
            transforms: 0,
            scene: None,
            notices: Vec::new(),
        });
    }
    let image = open_group_image(root.clone(), &path, measured)?;
    let summary = summarize(&image, &root.tag(&path))?;
    Ok(Validation {
        kind: Kind::OmeZarr,
        version: summary.version,
        series: 1,
        levels: summary.levels,
        extent: summary.extent,
        spacing: summary.spacing,
        orientation: summary.orientation,
        calibration: summary.calibration,
        frame_interval: summary.frame_interval,
        channels: summary.channels,
        frames: summary.frames,
        images: 1,
        labels: 0,
        shapes: 0,
        points: 0,
        tables: 0,
        consolidated,
        systems: summary.systems,
        transforms: summary.transforms,
        scene: image.scene_info(),
        notices: Vec::new(),
    })
}

fn open_group_image(root: Root, group: &str, measured: bool) -> Result<Image, Error> {
    match measured {
        true => Image::open_root(root, group),
        false => Image::open_root_metadata(root, group),
    }
}

fn open_spatial_image(root: Root, group: &str, measured: bool) -> Result<Image, Error> {
    match measured {
        true => Image::open_spatial(root, group),
        false => Image::open_spatial_metadata(root, group),
    }
}

fn validate_labels(
    root: &Root,
    names: &[String],
    consolidated: bool,
    measured: bool,
) -> Result<Validation, Error> {
    let summaries = root.parallel(names.len(), || {
        names
            .par_iter()
            .map(|name| {
                let group = format!("/{name}");
                let image = open_group_image(root.clone(), &group, measured)?;
                summarize(&image, &root.tag(&group))
            })
            .collect::<Result<Vec<_>, Error>>()
    })?;
    let summary = summaries
        .into_iter()
        .next()
        .ok_or_else(|| Error::Metadata {
            path: root.tag("/"),
            detail: "the labels store lists no label images".to_string(),
        })?;
    Ok(Validation {
        kind: Kind::OmeZarr,
        version: summary.version,
        series: names.len(),
        levels: summary.levels,
        extent: summary.extent,
        spacing: summary.spacing,
        orientation: summary.orientation,
        calibration: summary.calibration,
        frame_interval: summary.frame_interval,
        channels: summary.channels,
        frames: summary.frames,
        images: 0,
        labels: names.len(),
        shapes: 0,
        points: 0,
        tables: 0,
        consolidated,
        systems: summary.systems,
        transforms: summary.transforms,
        scene: None,
        notices: Vec::new(),
    })
}

fn validate_spatial(root: &Root, consolidated: bool, measured: bool) -> Result<Validation, Error> {
    let mut notices = spatial::validate_with_notices(root)?;
    let inventory = spatial::inventory(root)?.ok_or_else(|| Error::Metadata {
        path: root.tag("/"),
        detail: "the store declares no SpatialData container metadata".to_string(),
    })?;
    for notice in inventory.notices() {
        if !notices.contains(notice) {
            notices.push(notice.clone());
        }
    }
    let images = inventory.images();
    let labels = inventory.labels();
    let summarize_spatial = |name: &str, kind: &str| {
        let group = hcs::join(kind, name);
        let image = open_spatial_image(root.clone(), &group, measured)?;
        summarize(&image, &root.tag(&group))
    };
    let summaries = root.parallel(images.len(), || {
        images
            .par_iter()
            .map(|name| summarize_spatial(name, "/images"))
            .collect::<Result<Vec<_>, Error>>()
    })?;
    let label_summaries = root.parallel(labels.len(), || {
        labels
            .par_iter()
            .map(|name| summarize_spatial(name, "/labels"))
            .collect::<Result<Vec<_>, Error>>()
    })?;
    let version = if spatial::storage05(root)? {
        "0.5".to_string()
    } else {
        "0.4".to_string()
    };
    let summary = summaries
        .into_iter()
        .next()
        .or_else(|| label_summaries.into_iter().next())
        .unwrap_or_else(|| ImageSummary::empty(&version));
    Ok(Validation {
        kind: Kind::SpatialData,
        version,
        series: inventory.images().len() + inventory.labels().len(),
        levels: summary.levels,
        extent: summary.extent,
        spacing: summary.spacing,
        orientation: summary.orientation,
        calibration: summary.calibration,
        frame_interval: summary.frame_interval,
        channels: summary.channels,
        frames: summary.frames,
        images: inventory.images().len(),
        labels: inventory.labels().len(),
        shapes: inventory.shapes().len(),
        points: inventory.points().len(),
        tables: inventory.tables().len(),
        consolidated,
        systems: summary.systems,
        transforms: summary.transforms,
        scene: None,
        notices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Block, Channel, Fill, ImageSpec};
    use crate::zarr::write_image;
    use grana_base::sync::Cancel;
    use grana_core::{
        Calibration, Extent, Intensity, Level, NoData, Orientation, Spacing, VoxelData,
        VoxelFormat, VoxelSemantics,
    };

    #[test]
    fn validation_round_trips_ome_zarr_orientation_calibration_and_consolidated_metadata() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-validate-test-{}.ome.zarr",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        let levels = [Level::new(
            Extent::new(4, 3, 2),
            Spacing::new(0.5, 1.0, 2.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 255.0),
            window: Intensity::new(0.0, 255.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U8(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U8(vec![3; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        let orientations = [
            Some(Orientation::LeftToRight),
            Some(Orientation::AnteriorToPosterior),
            Some(Orientation::InferiorToSuperior),
        ];
        let mut spec = ImageSpec {
            name: "oriented",
            channels: std::slice::from_ref(&channel),
            levels: &levels,
            placement: [0.0; 3],
            frames: 1,
            interval: Some(2.5),
            sample: VoxelFormat::U8,
            calibration: Calibration::Declared,
            orientations,
            fill: Fill::EveryLevel(&fill),
            cancel: &cancel,
            progress: &mut progress,
            sidecar: None,
            metadata: &[],
        };
        write_image(&path, &mut spec).unwrap();
        let report = validate(&path).unwrap();
        assert_eq!(report.kind(), Kind::OmeZarr);
        assert_eq!(report.version(), "0.6");
        assert_eq!(report.levels(), 1);
        assert_eq!(report.extent(), [4, 3, 2]);
        assert_eq!(report.spacing(), [0.5, 1.0, 2.0]);
        assert_eq!(
            report.orientation(),
            [
                Some("left-to-right"),
                Some("anterior-to-posterior"),
                Some("inferior-to-superior")
            ]
        );
        assert_eq!(report.calibration(), "declared");
        assert_eq!(report.frame_interval(), 2.5);
        assert!(report.consolidated());
        let metadata_path = path.join("zarr.json");
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
        document["consolidated_metadata"]["metadata"]
            .as_object_mut()
            .unwrap()
            .iter_mut()
            .next()
            .unwrap()
            .1["consolidated_metadata"] = serde_json::json!({
            "kind": "inline",
            "must_understand": false,
            "metadata": {},
        });
        std::fs::write(&metadata_path, serde_json::to_vec(&document).unwrap()).unwrap();
        assert!(validate(&path).unwrap().consolidated());
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&metadata_path).unwrap()).unwrap();
        let entry = document["consolidated_metadata"]["metadata"]
            .as_object_mut()
            .unwrap()
            .iter_mut()
            .next()
            .unwrap();
        entry
            .1
            .as_object_mut()
            .unwrap()
            .remove("consolidated_metadata");
        entry.1["attributes"] = serde_json::json!({"stale": true});
        std::fs::write(&metadata_path, serde_json::to_vec(&document).unwrap()).unwrap();
        let error = validate(&path).unwrap_err().to_string();
        assert!(error.contains("consolidated metadata"), "{error}");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn bare_v2_zarr_array_validates_and_reads() {
        let path =
            std::env::temp_dir().join(format!("grana-zarr-bare-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join(".zarray"),
            br#"{"chunks":[2,2,2],"compressor":null,"dimension_separator":".","dtype":"|u1","fill_value":0,"filters":null,"order":"C","shape":[2,2,2],"zarr_format":2}"#,
        )
        .unwrap();
        std::fs::write(path.join("0.0.0"), [1u8, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let report = validate(&path).unwrap();
        assert_eq!(report.kind(), Kind::Array);
        assert_eq!(report.version(), "v2");
        assert_eq!(report.extent(), [2, 2, 2]);
        assert_eq!(report.channels(), 1);
        assert_eq!(report.transforms(), 0);
        let image = Image::open(&path).unwrap();
        let data = image.read_region(0, 0, 0, 0..2, 0..2, 0..2).unwrap();
        assert_eq!(data, VoxelData::U8(vec![1, 2, 3, 4, 5, 6, 7, 8]));
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn bare_v2_multichannel_array_reads_each_channel_and_validates_group() {
        let root =
            std::env::temp_dir().join(format!("grana-zarr-bare-group-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let group = root.join("volumes").join("raw");
        std::fs::create_dir_all(&group).unwrap();
        std::fs::write(root.join(".zgroup"), br#"{"zarr_format":2}"#).unwrap();
        std::fs::write(
            group.join(".zarray"),
            br#"{"chunks":[2,2,2,2],"compressor":null,"dtype":"|u1","fill_value":0,"filters":null,"order":"C","shape":[3,2,2,2],"zarr_format":2}"#,
        )
        .unwrap();
        let first = (0u8..8).chain(10u8..18).collect::<Vec<_>>();
        let second = (20u8..28).chain([0u8; 8]).collect::<Vec<_>>();
        std::fs::write(group.join("0.0.0.0"), first).unwrap();
        std::fs::write(group.join("1.0.0.0"), second).unwrap();
        let report = validate_group(&root, "volumes/raw").unwrap();
        assert_eq!(report.kind(), Kind::Array);
        assert_eq!(report.version(), "v2");
        assert_eq!(report.extent(), [2, 2, 2]);
        assert_eq!(report.channels(), 3);
        let image = Image::open_group(&root, "/volumes/raw").unwrap();
        for channel in 0..3 {
            let expected = (0u8..8)
                .map(|index| index + channel as u8 * 10)
                .collect::<Vec<_>>();
            let data = image.read_region(0, 0, channel, 0..2, 0..2, 0..2).unwrap();
            assert_eq!(data, VoxelData::U8(expected));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn validation_hints_legacy_spatialdata_migration() {
        let path = std::env::temp_dir().join(format!(
            "grana-zarr-legacy-spatial-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(".zgroup"), br#"{"zarr_format":2}"#).unwrap();
        std::fs::write(
            path.join(".zattrs"),
            br#"{"spatialdata_attrs":{"version":"0.1"}}"#,
        )
        .unwrap();
        let error = validate(&path).unwrap_err().to_string();
        assert!(error.contains("storage format 0.4"), "{error}");
        assert!(error.contains("legacy"), "{error}");
        let _ = std::fs::remove_dir_all(&path);
    }
}
