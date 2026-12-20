use grana_sync::Cancel;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use zarrs::array::codec::ZstdCodec;
use zarrs::array::{Array, ArrayBuilder, DataType, Element, FillValue, data_type};
use zarrs::filesystem::FilesystemStore;
use zarrs::group::GroupBuilder;

use crate::zarr::GroupImage;
use crate::zarr::chunk::Chunk;
use crate::zarr::error::Error;
use crate::zarr::metadata::{Axis, AxisKind, Dataset};
use crate::zarr::parallel;
use crate::zarr::shape;
use grana_volume::{Calibration, Level};

const LABEL_LIMIT: usize = u32::MAX as usize;
const CANCELLED: &str = "the write was cancelled";

pub(crate) type ChunkFill<'a> =
    dyn Fn(usize, u32, [u32; 3], [u32; 3], &mut [u32]) -> Result<(), String> + Send + Sync + 'a;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dtype {
    U8,
    U16,
    U32,
}

impl Dtype {
    pub(crate) fn of(labels: usize) -> Self {
        if labels <= usize::from(u8::MAX) {
            Self::U8
        } else if labels <= usize::from(u16::MAX) {
            Self::U16
        } else {
            Self::U32
        }
    }

    pub(crate) fn bytes(self) -> u64 {
        match self {
            Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4,
        }
    }

    fn data_type(self) -> DataType {
        match self {
            Self::U8 => data_type::uint8(),
            Self::U16 => data_type::uint16(),
            Self::U32 => data_type::uint32(),
        }
    }

    fn fill(self) -> FillValue {
        match self {
            Self::U8 => FillValue::from(0u8),
            Self::U16 => FillValue::from(0u16),
            Self::U32 => FillValue::from(0u32),
        }
    }
}

trait Sample: Element + Copy + Default {
    fn of(value: u32) -> Result<Self, String>;

    fn bytes() -> usize {
        size_of::<Self>()
    }
}

impl Sample for u8 {
    fn of(value: u32) -> Result<Self, String> {
        u8::try_from(value)
            .map_err(|_| format!("a uint8 label image cannot hold the label {value}"))
    }
}

impl Sample for u16 {
    fn of(value: u32) -> Result<Self, String> {
        u16::try_from(value)
            .map_err(|_| format!("a uint16 label image cannot hold the label {value}"))
    }
}

impl Sample for u32 {
    fn of(value: u32) -> Result<Self, String> {
        Ok(value)
    }
}

pub struct LabelSpec<'a> {
    pub name: &'a str,
    pub frames: &'a [u32],
    pub labels: usize,
    pub color: [f32; 3],
    pub opacity: f32,
    pub properties: &'a [(u32, String)],
    pub fill: &'a ChunkFill<'a>,
    pub cancel: &'a Cancel,
    pub progress: &'a mut dyn FnMut(usize, usize),
}

impl LabelSpec<'_> {
    fn cancelled(&self) -> bool {
        self.cancel.cancelled()
    }
}

pub struct ArchiveSpec<'a> {
    pub levels: &'a [Level],
    pub frames: u32,
    pub interval: f32,
    pub calibration: Calibration,
    pub placement: [f32; 3],
    pub label: LabelSpec<'a>,
}

pub struct Written {
    path: PathBuf,
    name: String,
    labels: usize,
    frames: usize,
    bytes: u64,
}

impl Written {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn labels(&self) -> usize {
        self.labels
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

pub fn write(path: &Path, spec: LabelSpec<'_>) -> Result<Written, Error> {
    write_group(path, "/", spec)
}

pub fn write_group(path: &Path, group: &str, mut spec: LabelSpec<'_>) -> Result<Written, Error> {
    let directory = path.join(group.trim_start_matches('/'));
    let fail = |detail: String| Error::Write {
        path: directory.display().to_string(),
        detail,
    };
    identity(&spec).map_err(&fail)?;
    if !directory.join("zarr.json").is_file() {
        return Err(Error::Unsupported {
            path: directory.display().to_string(),
            detail: "label images are written into OME-Zarr 0.6 (zarr v3) datasets".to_string(),
        });
    }
    let image = GroupImage::open_group(path, group).map_err(|error| fail(error.to_string()))?;
    let frame = LabelFrame::of_image(&image);
    let layout = layout(&frame, &spec).map_err(&fail)?;
    label_index(&directory, image.version()).map_err(&fail)?;
    let root = directory.join("labels").join(spec.name);
    let expected =
        crate::zarr::space::label_space(image.pyramid().levels(), spec.frames.len(), spec.labels);
    grana_file::require(&root, expected).map_err(|error| fail(error.to_string()))?;
    let atomic = grana_file::Atomic::directory(&root).map_err(|error| fail(error.to_string()))?;
    let temporary = atomic
        .staging()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .expect("the label staging names a folder");
    let label_group = crate::zarr::hcs::join(&crate::zarr::hcs::join(group, "labels"), &temporary);
    build(path, &label_group, &frame, &layout, &mut spec).map_err(&fail)?;
    let bytes = grana_file::bytes(atomic.staging())
        .map_err(|error| fail(format!("failed to measure the written labels: {error}")))?;
    if spec.cancelled() {
        return Err(fail(CANCELLED.to_string()));
    }
    let published = atomic
        .commit_held()
        .map_err(|error| fail(error.to_string()))?;
    let index = match label_index(&directory, image.version()) {
        Ok(index) => index,
        Err(detail) => {
            published
                .rollback()
                .map_err(|error| fail(error.to_string()))?;
            return Err(fail(detail));
        }
    };
    if let Err(detail) = index.publish(spec.name) {
        published
            .rollback()
            .map_err(|error| fail(error.to_string()))?;
        return Err(fail(detail));
    }
    published.publish().map_err(|error| {
        fail(format!(
            "the labels are published, but the version they replace cannot be dropped: {error}"
        ))
    })?;
    crate::zarr::consolidate::refresh(path).map_err(&fail)?;
    Ok(Written {
        path: root,
        name: spec.name.to_string(),
        labels: spec.labels,
        frames: spec.frames.len(),
        bytes,
    })
}

pub fn write_archive(path: &Path, archive: ArchiveSpec<'_>) -> Result<Written, Error> {
    let ArchiveSpec {
        levels,
        frames,
        interval,
        calibration,
        placement,
        mut label,
    } = archive;
    let fail = |detail: String| Error::Write {
        path: path.display().to_string(),
        detail,
    };
    identity(&label).map_err(&fail)?;
    let archive = crate::zarr::ozx::is_archive(path);
    if archive {
        if path.is_dir() {
            return Err(fail(
                "the label archive destination is a folder".to_string(),
            ));
        }
    } else if path.is_file() {
        return Err(fail("the label archive destination is a file".to_string()));
    }
    let frame =
        LabelFrame::of_archive(levels, frames, interval, calibration, placement).map_err(&fail)?;
    let layout = layout(&frame, &label).map_err(&fail)?;
    let expected = crate::zarr::space::label_space(&frame.levels, label.frames.len(), label.labels);
    grana_file::require(path, expected).map_err(|error| fail(error.to_string()))?;
    if archive {
        let staging = crate::zarr::ozx::staging_path(path).map_err(&fail)?;
        let outcome = (|| -> Result<Written, Error> {
            let label_group = format!("/{}", label.name);
            build(&staging, &label_group, &frame, &layout, &mut label).map_err(&fail)?;
            if label.cancelled() {
                return Err(fail(CANCELLED.to_string()));
            }
            let root = json!({
                "zarr_format": 3,
                "node_type": "group",
                "attributes": {
                    "ome": {
                        "version": frame.version,
                        "labels": [label.name],
                    },
                },
            });
            let root_bytes = serde_json::to_vec(&root).map_err(|error| fail(error.to_string()))?;
            std::fs::write(staging.join("zarr.json"), root_bytes).map_err(|error| {
                fail(format!(
                    "failed to write the label archive metadata: {error}"
                ))
            })?;
            crate::zarr::consolidate::refresh(&staging).map_err(&fail)?;
            let bytes = crate::zarr::ozx::pack(&staging, path).map_err(&fail)?;
            Ok(Written {
                path: path.to_path_buf(),
                name: label.name.to_string(),
                labels: label.labels,
                frames: label.frames.len(),
                bytes,
            })
        })();
        let _ = std::fs::remove_dir_all(&staging);
        return outcome;
    }
    let atomic = grana_file::Atomic::directory(path).map_err(|error| fail(error.to_string()))?;
    let staging = atomic.staging();
    let label_group = format!("/{}", label.name);
    build(staging, &label_group, &frame, &layout, &mut label).map_err(&fail)?;
    if label.cancelled() {
        return Err(fail(CANCELLED.to_string()));
    }
    let root = json!({
        "zarr_format": 3,
        "node_type": "group",
        "attributes": {
            "ome": {
                "version": frame.version,
                "labels": [label.name],
            },
        },
    });
    let root_bytes = serde_json::to_vec(&root).map_err(|error| fail(error.to_string()))?;
    std::fs::write(staging.join("zarr.json"), root_bytes).map_err(|error| {
        fail(format!(
            "failed to write the label archive metadata: {error}"
        ))
    })?;
    crate::zarr::consolidate::refresh(staging).map_err(&fail)?;
    let bytes = grana_file::bytes(staging)
        .map_err(|error| fail(format!("failed to measure the written labels: {error}")))?;
    atomic.commit().map_err(|error| {
        fail(format!(
            "failed to move the label archive into place: {error}"
        ))
    })?;
    Ok(Written {
        path: path.to_path_buf(),
        name: label.name.to_string(),
        labels: label.labels,
        frames: label.frames.len(),
        bytes,
    })
}

pub(crate) fn write_inside(
    root: &Path,
    group: &str,
    mut spec: LabelSpec<'_>,
) -> Result<String, String> {
    identity(&spec)?;
    assert!(
        root.join("zarr.json").is_file(),
        "a dataset holds its image before it holds its labels"
    );
    let image = GroupImage::open_group(root, group).map_err(|error| error.to_string())?;
    let frame = LabelFrame::of_image(&image);
    let layout = layout(&frame, &spec)?;
    let label_group = crate::zarr::hcs::join(&crate::zarr::hcs::join(group, "labels"), spec.name);
    build(root, &label_group, &frame, &layout, &mut spec)?;
    if spec.cancelled() {
        return Err(CANCELLED.to_string());
    }
    Ok(image.version().to_string())
}

pub(crate) fn write_index(
    root: &Path,
    group: &str,
    version: &str,
    names: &[String],
) -> Result<(), String> {
    let directory = root.join(group.trim_start_matches('/')).join("labels");
    std::fs::create_dir_all(&directory).map_err(|error| {
        format!(
            "failed to create the labels group of {}: {error}",
            directory.display()
        )
    })?;
    let value = json!({
        "zarr_format": 3,
        "node_type": "group",
        "attributes": { "ome": { "version": version, "labels": names } },
    });
    let bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
    std::fs::write(directory.join("zarr.json"), bytes).map_err(|error| {
        format!(
            "failed to write the metadata of the labels group of {}: {error}",
            directory.display()
        )
    })
}

fn identity(spec: &LabelSpec<'_>) -> Result<(), String> {
    assert!(
        !spec.name.is_empty() && !spec.name.contains('/') && !spec.name.contains('\\'),
        "a label image name is a path segment"
    );
    if spec.labels == 0 {
        return Err("a label image holds at least one label".to_string());
    }
    if spec.labels > LABEL_LIMIT {
        return Err(format!(
            "a label image addresses at most {LABEL_LIMIT} labels, and {} were named",
            spec.labels
        ));
    }
    assert!(
        spec.color.iter().all(|value| (0.0..=1.0).contains(value)),
        "a label color is a unit rgb triple"
    );
    assert!(
        (0.0..=1.0).contains(&spec.opacity),
        "a label color is a unit opacity"
    );
    Ok(())
}

struct Layout {
    kinds: Vec<Kind>,
    x: usize,
    y: usize,
    z: Option<usize>,
}

struct LabelFrame {
    version: String,
    minor: u32,
    axes: Vec<Axis>,
    datasets: Vec<Dataset>,
    levels: Vec<Level>,
    frames: u32,
    calibration: Calibration,
    force_display: bool,
}

impl LabelFrame {
    fn of_image(image: &GroupImage) -> Self {
        Self {
            version: image.version().to_string(),
            minor: image.minor(),
            axes: image.axes().to_vec(),
            datasets: image.datasets().to_vec(),
            levels: image.pyramid().levels().to_vec(),
            frames: image.pyramid().frame_count(),
            calibration: image.pyramid().calibration(),
            force_display: false,
        }
    }

    fn of_archive(
        levels: &[Level],
        frames: u32,
        interval: f32,
        calibration: Calibration,
        placement: [f32; 3],
    ) -> Result<Self, String> {
        if levels.is_empty() {
            return Err("a label archive writes at least one resolution level".to_string());
        }
        if frames == 0 {
            return Err("a label archive covers at least one frame".to_string());
        }
        if !(interval.is_finite() && interval > 0.0) {
            return Err("a label archive needs a positive frame interval".to_string());
        }
        if placement.iter().any(|value| !value.is_finite()) {
            return Err("a label archive needs a finite placement".to_string());
        }
        let measured = calibration.measured();
        let axes = crate::zarr::metadata::standard_axes(measured)?;
        let first = levels[0];
        let matrix = crate::zarr::schema::placement(first, 3);
        let inverse = crate::zarr::schema::inverse(matrix);
        let datasets = levels
            .iter()
            .enumerate()
            .map(|(level, value)| {
                let basis = value.basis();
                let step = [basis.step(0), basis.step(1), basis.step(2)].map(f64::from);
                let spacing = if measured {
                    step
                } else {
                    let base = first.voxel().map(f64::from);
                    [0, 1, 2].map(|axis| step[axis] / base[axis])
                };
                let center = value.voxel_center([0.0, 0.0, 0.0]);
                let point =
                    [0, 1, 2].map(|axis| f64::from(placement[axis]) + f64::from(center[axis]));
                let translation = [0, 1, 2].map(|row| {
                    (0..3)
                        .map(|column| inverse[row][column] * point[column])
                        .sum::<f64>()
                });
                let scale = [f64::from(interval), 1.0, spacing[2], spacing[1], spacing[0]];
                Dataset {
                    path: level.to_string(),
                    scale: scale.to_vec(),
                    translation: vec![0.0, 0.0, translation[0], translation[1], translation[2]],
                    columns: [[0.0; 3]; 3],
                    origin: [0.0; 3],
                    placed: true,
                }
            })
            .collect();
        Ok(Self {
            version: "0.6".to_string(),
            minor: 6,
            axes,
            datasets,
            levels: levels.to_vec(),
            frames,
            calibration,
            force_display: true,
        })
    }
}

fn layout(frame: &LabelFrame, spec: &LabelSpec<'_>) -> Result<Layout, String> {
    if frame.minor < 5 {
        return Err(format!(
            "label images are written into OME-Zarr 0.5 or newer datasets, not {}",
            frame.version
        ));
    }
    if spec.frames.is_empty()
        || spec
            .frames
            .iter()
            .any(|frame_index| *frame_index >= frame.frames)
    {
        return Err(format!(
            "the exported frames must lie inside the {} frames of the dataset",
            frame.frames
        ));
    }
    if spec.frames.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("the exported frames are ordered and unique".to_string());
    }
    let axes = &frame.axes;
    let kinds = axes
        .iter()
        .map(kind)
        .collect::<Result<Vec<Kind>, String>>()?;
    let space = kinds
        .iter()
        .enumerate()
        .filter(|(_, kind)| **kind == Kind::Space)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if space.len() < 2 {
        return Err("the dataset does not name two spatial axes to label".to_string());
    }
    let x = axes.len() - 1;
    let y = axes.len() - 2;
    let z = (space.len() == 3).then_some(axes.len() - 3);
    let canonical = space
        == match z {
            Some(z) => vec![z, y, x],
            None => vec![y, x],
        }
        && axes[x].name().eq_ignore_ascii_case("x")
        && axes[y].name().eq_ignore_ascii_case("y")
        && z.is_none_or(|z| axes[z].name().eq_ignore_ascii_case("z"));
    if !canonical {
        return Err(
            "label images are written into datasets whose space axes are ordered z, y, x"
                .to_string(),
        );
    }
    if frame.datasets.len() != frame.levels.len() {
        return Err("the dataset does not describe the scales of its levels".to_string());
    }
    for dataset in &frame.datasets {
        if dataset.scale.len() != axes.len() || dataset.translation.len() != axes.len() {
            return Err(
                "the level transform does not describe every axis of the dataset".to_string(),
            );
        }
        if dataset
            .scale
            .iter()
            .chain(&dataset.translation)
            .any(|value| !value.is_finite())
        {
            return Err("the level transform holds a non-finite component".to_string());
        }
    }
    Ok(Layout { kinds, x, y, z })
}

fn build(
    root: &Path,
    label_group: &str,
    frame_data: &LabelFrame,
    layout: &Layout,
    spec: &mut LabelSpec<'_>,
) -> Result<(), String> {
    let Layout { kinds, x, y, z } = layout;
    let (x, y, z) = (*x, *y, *z);
    let axes = &frame_data.axes;
    let axes_json = axes.iter().map(Axis::json).collect::<Vec<_>>();
    let mut orientations = [None; 3];
    for axis in axes {
        if let Some(component) = crate::zarr::axes::component(axis.name()) {
            orientations[component] = axis.orientation();
        }
    }
    let schema = crate::zarr::schema::Schema::of(frame_data.minor);
    let datasets = frame_data
        .datasets
        .iter()
        .enumerate()
        .map(|(level, dataset)| {
            crate::zarr::schema::dataset(
                schema,
                &level.to_string(),
                &dataset.scale,
                &dataset.translation,
            )
        })
        .collect::<Vec<_>>();
    let display = match schema {
        crate::zarr::schema::Schema::Direct => None,
        crate::zarr::schema::Schema::Named => {
            let level = frame_data.levels[0];
            let spatial = kinds.iter().filter(|kind| **kind == Kind::Space).count();
            let matrix = crate::zarr::schema::placement(level, spatial);
            (frame_data.force_display || crate::zarr::schema::rotated(level, spatial)).then_some(
                crate::zarr::schema::Display {
                    matrix,
                    dropped: kinds
                        .iter()
                        .enumerate()
                        .filter_map(|(index, kind)| (*kind != Kind::Space).then_some(index))
                        .collect(),
                    spatial,
                    measured: frame_data.calibration.measured(),
                    orientations: crate::zarr::schema::oriented(orientations, matrix, spatial),
                },
            )
        }
    };
    let multiscales =
        crate::zarr::schema::multiscales(schema, spec.name, &axes_json, datasets, display);
    let colors = (1..=spec.labels)
        .map(|label| {
            json!({
                "label-value": label,
                "rgba": [
                    (spec.color[0] * 255.0).round() as u8,
                    (spec.color[1] * 255.0).round() as u8,
                    (spec.color[2] * 255.0).round() as u8,
                    (spec.opacity * 255.0).round() as u8,
                ],
            })
        })
        .collect::<Vec<_>>();
    let properties = spec
        .properties
        .iter()
        .map(|(label, name)| json!({ "label-value": label, "name": name }))
        .collect::<Vec<_>>();
    let source = "../../";
    let image_label = json!({
        "colors": colors,
        "properties": properties,
        "source": { "image": source },
    });
    let label_attributes = json!({
        "ome": {
            "version": frame_data.version,
            "multiscales": multiscales,
            "image-label": image_label,
        },
    });
    let store = Arc::new(
        FilesystemStore::new(root).map_err(|error| format!("failed to open the store: {error}"))?,
    );
    let mut group_builder = GroupBuilder::new();
    group_builder.attributes(
        label_attributes
            .as_object()
            .expect("label attributes are a json object")
            .clone(),
    );
    let node = group_builder
        .build(store.clone(), label_group)
        .map_err(|error| error.to_string())?;
    node.store_metadata().map_err(|error| error.to_string())?;
    let levels = frame_data.levels.len();
    let per_level = (0..levels)
        .map(|level| {
            let extent = frame_data.levels[level].extent();
            let chunk = chunk_shape(shape::of(extent), kinds, x, y, z);
            spatial_chunks(extent, &chunk, x, y, z)
        })
        .collect::<Vec<_>>();
    let total = per_level.iter().sum::<usize>() * spec.frames.len();
    let dtype = Dtype::of(spec.labels);
    let mut base = 0;
    for (level, chunks) in per_level.iter().enumerate() {
        if spec.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let extent = frame_data.levels[level].extent();
        let spatial = shape::of(extent);
        let chunk = chunk_shape(spatial, kinds, x, y, z);
        let array_shape = array_shape(extent, frame_data.frames, kinds);
        let names = axes
            .iter()
            .map(|axis| axis.name().to_string())
            .collect::<Vec<_>>();
        let array = ArrayBuilder::new(array_shape, chunk.clone(), dtype.data_type(), dtype.fill())
            .subchunk_shape(subchunk_shape(spatial, kinds, x, y, z))
            .bytes_to_bytes_codecs(vec![Arc::new(ZstdCodec::new(3, false))])
            .dimension_names(Some(names))
            .build(
                store.clone(),
                &crate::zarr::hcs::join(label_group, &level.to_string()),
            )
            .map_err(|error| error.to_string())?;
        array.store_metadata().map_err(|error| error.to_string())?;
        let slice = Slice {
            frame: frame_data,
            level,
            frames: spec.frames,
        };
        let geometry = Geometry {
            kinds,
            x,
            y,
            z,
            chunk: &chunk,
        };
        match dtype {
            Dtype::U8 => write_level::<_, u8>(
                &array,
                slice,
                geometry,
                base,
                total,
                spec.fill,
                &mut *spec.progress,
            )?,
            Dtype::U16 => write_level::<_, u16>(
                &array,
                slice,
                geometry,
                base,
                total,
                spec.fill,
                &mut *spec.progress,
            )?,
            Dtype::U32 => write_level::<_, u32>(
                &array,
                slice,
                geometry,
                base,
                total,
                spec.fill,
                &mut *spec.progress,
            )?,
        }
        base += chunks * spec.frames.len();
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Slice<'a> {
    frame: &'a LabelFrame,
    level: usize,
    frames: &'a [u32],
}

#[derive(Clone, Copy)]
struct Geometry<'a> {
    kinds: &'a [Kind],
    x: usize,
    y: usize,
    z: Option<usize>,
    chunk: &'a [u64],
}

fn write_level<S, T>(
    array: &Array<S>,
    slice: Slice<'_>,
    geometry: Geometry<'_>,
    base: usize,
    total: usize,
    fill: &ChunkFill<'_>,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), String>
where
    S: ?Sized + zarrs::storage::WritableStorageTraits + Sync + 'static,
    T: Sample,
{
    let Slice {
        frame: frame_data,
        level,
        frames,
    } = slice;
    let Geometry {
        kinds,
        x,
        y,
        z,
        chunk,
    } = geometry;
    let extent = frame_data.levels[level].extent();
    let spatial = [extent.x(), extent.y(), extent.z()];
    let depth = z.map_or(1, |z| chunk[z]);
    let depth_extent = if z.is_some() { spatial[2] } else { 1 };
    let block = Chunk::new([
        chunk[x] as u32,
        chunk[y] as u32,
        if z.is_some() { depth as u32 } else { 1 },
    ]);
    let counts = [
        u64::from(spatial[0]).div_ceil(chunk[x]),
        u64::from(spatial[1]).div_ceil(chunk[y]),
        u64::from(depth_extent).div_ceil(depth),
    ];
    let columns = counts[0] as usize;
    let planes = columns * counts[1] as usize;
    let per_frame = planes * counts[2] as usize;
    parallel::write_each(
        frames.len() * per_frame,
        &mut |done, _| progress(base + done, total),
        |index| {
            let frame = frames[index / per_frame];
            let held = index % per_frame;
            let coords = [
                (held % columns) as u64,
                ((held % planes) / columns) as u64,
                (held / planes) as u64,
            ];
            let origin = [
                (coords[0] * chunk[x]) as u32,
                (coords[1] * chunk[y]) as u32,
                (coords[2] * depth) as u32,
            ];
            let length = [
                chunk[x].min(u64::from(spatial[0] - origin[0])) as u32,
                chunk[y].min(u64::from(spatial[1] - origin[1])) as u32,
                depth.min(u64::from(depth_extent - origin[2])) as u32,
            ];
            let voxels = (length[0] as usize) * (length[1] as usize) * (length[2] as usize);
            let mut region = vec![0u32; voxels];
            fill(level, frame, origin, length, &mut region)?;
            let mut staged = Vec::with_capacity(voxels);
            for value in region {
                staged.push(T::of(value)?);
            }
            let mut data = vec![T::default(); block.voxels()];
            block.stage(length, &staged, &mut data);
            let indices = kinds
                .iter()
                .enumerate()
                .map(|(index, kind)| match kind {
                    Kind::Time => u64::from(frame),
                    Kind::Channel | Kind::Other => 0,
                    Kind::Space if index == x => coords[0],
                    Kind::Space if index == y => coords[1],
                    Kind::Space => coords[2],
                })
                .collect::<Vec<_>>();
            array
                .store_chunk(&indices, data)
                .map_err(|error| error.to_string())?;
            Ok((block.voxels() * T::bytes()) as u64)
        },
    )?;
    Ok(())
}

struct Index {
    path: PathBuf,
    value: Value,
}

impl Index {
    fn publish(mut self, name: &str) -> Result<(), String> {
        let labels = self
            .value
            .get_mut("attributes")
            .and_then(|attributes| attributes.get_mut("ome"))
            .and_then(|ome| ome.get_mut("labels"))
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "the labels group carries an invalid labels list".to_string())?;
        if !labels.iter().any(|value| value.as_str() == Some(name)) {
            labels.push(Value::String(name.to_string()));
        }
        let bytes = serde_json::to_vec(&self.value).map_err(|error| error.to_string())?;
        grana_file::write(&self.path, &bytes)
            .map_err(|error| format!("failed to publish the metadata of the labels group: {error}"))
    }
}

fn label_index(directory: &Path, version: &str) -> Result<Index, String> {
    let path = directory.join("labels").join("zarr.json");
    let mut value = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map_err(|error| format!("the labels group carries invalid metadata: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({
            "zarr_format": 3,
            "node_type": "group",
            "attributes": {},
        }),
        Err(error) => {
            return Err(format!(
                "failed to read the metadata of the labels group: {error}"
            ));
        }
    };
    let attributes = value
        .get_mut("attributes")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "the labels group carries invalid metadata".to_string())?;
    let ome = attributes
        .entry("ome".to_string())
        .or_insert_with(|| json!({ "version": version }));
    let object = ome
        .as_object_mut()
        .ok_or_else(|| "the labels group carries invalid ome metadata".to_string())?;
    let held = object
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or(version);
    if held != version {
        return Err(format!(
            "the dataset labels its images with OME-Zarr {held}, not {version}"
        ));
    }
    object
        .entry("version".to_string())
        .or_insert_with(|| json!(version));
    let labels = object
        .entry("labels".to_string())
        .or_insert_with(|| json!([]));
    if !labels.is_array() {
        return Err("the labels group carries an invalid labels list".to_string());
    }
    Ok(Index { path, value })
}

fn spatial_chunks(
    extent: grana_volume::Extent,
    chunk: &[u64],
    x: usize,
    y: usize,
    z: Option<usize>,
) -> usize {
    let spatial = [extent.x(), extent.y(), extent.z()];
    let (depth, depth_extent) = z.map_or((1, 1), |z| (chunk[z], spatial[2]));
    (u64::from(spatial[0]).div_ceil(chunk[x])
        * u64::from(spatial[1]).div_ceil(chunk[y])
        * u64::from(depth_extent).div_ceil(depth)) as usize
}

fn chunk_shape(extent: [u32; 3], kinds: &[Kind], x: usize, y: usize, z: Option<usize>) -> Vec<u64> {
    let mut chunk = vec![1u64; kinds.len()];
    let shard = shape::shard(extent);
    chunk[x] = u64::from(shard[0]);
    chunk[y] = u64::from(shard[1]);
    if let Some(z) = z {
        chunk[z] = u64::from(shard[2]);
    }
    chunk
}

fn subchunk_shape(
    extent: [u32; 3],
    kinds: &[Kind],
    x: usize,
    y: usize,
    z: Option<usize>,
) -> Vec<u64> {
    let mut chunk = vec![1u64; kinds.len()];
    let inner = shape::inner(extent);
    chunk[x] = u64::from(inner[0]);
    chunk[y] = u64::from(inner[1]);
    if let Some(z) = z {
        chunk[z] = u64::from(inner[2]);
    }
    chunk
}

fn array_shape(extent: grana_volume::Extent, frames: u32, kinds: &[Kind]) -> Vec<u64> {
    let spatial = [extent.x(), extent.y(), extent.z()];
    let x = kinds.len() - 1;
    let y = kinds.len() - 2;
    let mut shape = vec![1u64; kinds.len()];
    for (index, kind) in kinds.iter().enumerate() {
        shape[index] = match kind {
            Kind::Time => u64::from(frames),
            Kind::Channel => 1,
            Kind::Other => 1,
            Kind::Space if index == x => u64::from(spatial[0]),
            Kind::Space if index == y => u64::from(spatial[1]),
            Kind::Space => u64::from(spatial[2]),
        };
    }
    shape
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Time,
    Channel,
    Space,
    Other,
}

fn kind(axis: &Axis) -> Result<Kind, String> {
    match axis.kind() {
        AxisKind::Space => Ok(Kind::Space),
        AxisKind::Time => Ok(Kind::Time),
        AxisKind::Channel => Ok(Kind::Channel),
        AxisKind::Other => Ok(Kind::Other),
    }
}
