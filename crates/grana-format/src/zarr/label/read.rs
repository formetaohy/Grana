use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use grana_volume::Level;
use serde_json::{Map, Value};
use zarrs::array::data_type::{
    bool as bool_type, int8, int16, int32, int64, uint8, uint16, uint32, uint64,
};
use zarrs::array::{Array, ArraySubset, DataType};
use zarrs::group::Group;
use zarrs::storage::{ReadableStorageTraits, StoreKey};

use crate::zarr::axes::{self, Layout};
use crate::zarr::error::Error;
use crate::zarr::frame::Frame;
use crate::zarr::metadata;
use crate::zarr::root::Root;

const MARKERS: [&str; 3] = ["zarr.json", ".zgroup", ".zattrs"];

pub struct Labels {
    images: Vec<Label>,
}

impl Labels {
    pub fn empty() -> Self {
        Self { images: Vec::new() }
    }

    pub fn read_archive(path: &Path) -> Result<Self, Error> {
        let root = Root::local(path)?;
        let opened = Group::open(root.listable(), "/").map_err(|error| Error::Open {
            path: root.tag("/"),
            detail: error.to_string(),
        })?;
        let names = names(&root.tag("/"), opened.attributes())?;
        let readable = root.readable();
        let mut images = Vec::with_capacity(names.len());
        for name in names {
            images.push(image(&root, "/", &name, readable.clone(), None)?);
        }
        Ok(Self { images })
    }

    pub fn images(&self) -> &[Label] {
        &self.images
    }

    pub fn get(&self, name: &str) -> Option<&Label> {
        self.images.iter().find(|label| label.name() == name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.images.iter().map(Label::name)
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    Bool,
}

struct LevelArray {
    path: String,
    array: Arc<Array<dyn ReadableStorageTraits>>,
    layout: Layout,
    kind: Kind,
}

pub struct Label {
    origin: String,
    name: String,
    frames: u32,
    levels: Vec<LevelArray>,
    geometry: Vec<Level>,
}

impl Label {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn level_count(&self) -> usize {
        self.levels.len()
    }

    pub fn level(&self, index: usize) -> Option<Level> {
        self.geometry.get(index).copied()
    }

    pub fn read(
        &self,
        time: u32,
        level: usize,
        ranges: &[Range<u32>; 3],
        shift: [i64; 3],
    ) -> Result<Vec<u32>, Error> {
        let Some(level) = self.levels.get(level) else {
            return Err(Error::Region {
                array: self.origin.clone(),
                detail: "the requested resolution level does not exist".to_string(),
            });
        };
        let frame = if self.frames == 1 { 0 } else { time };
        if frame >= self.frames {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: format!(
                    "the label image holds {} frames but frame {time} was requested",
                    self.frames
                ),
            });
        }
        let extent = level.layout.extent;
        let limits = [extent.x(), extent.y(), extent.z()];
        for axis in 0..3 {
            if ranges[axis].start >= ranges[axis].end || ranges[axis].end > limits[axis] {
                return Err(Error::Region {
                    array: level.path.clone(),
                    detail: "the region lies outside the label extent".to_string(),
                });
            }
        }
        let dims = [
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        ];
        let volume = dims
            .iter()
            .try_fold(1usize, |held, dim| held.checked_mul(*dim as usize))
            .ok_or_else(|| Error::Region {
                array: level.path.clone(),
                detail: "the requested label region exceeds the addressable voxel count"
                    .to_string(),
            })?;
        let mut output = vec![0u32; volume];
        let mut source = [0..0, 0..0, 0..0];
        for axis in 0..3 {
            let low = i64::from(ranges[axis].start) + shift[axis];
            let high = i64::from(ranges[axis].end) + shift[axis];
            source[axis] = low.clamp(0, i64::from(limits[axis])) as u32
                ..high.clamp(0, i64::from(limits[axis])) as u32;
        }
        if source.iter().any(Range::is_empty) {
            return Ok(output);
        }
        let subset = ArraySubset::new_with_ranges(&level.layout.ranges(
            u64::from(frame),
            0,
            source[0].clone(),
            source[1].clone(),
            source[2].clone(),
        ));
        let data = retrieve(&level.array, &subset, &level.path, level.kind)?;
        let widths = [
            (source[0].end - source[0].start) as usize,
            (source[1].end - source[1].start) as usize,
            (source[2].end - source[2].start) as usize,
        ];
        let decoded = widths
            .iter()
            .try_fold(1usize, |held, width| held.checked_mul(*width));
        if decoded != Some(data.len()) {
            return Err(Error::Read {
                array: level.path.clone(),
                detail: "the decoded label region has an unexpected voxel count".to_string(),
            });
        }
        let mut offset = [0i64; 3];
        for axis in 0..3 {
            offset[axis] =
                i64::from(source[axis].start) - (i64::from(ranges[axis].start) + shift[axis]);
        }
        for z in 0..widths[2] {
            for y in 0..widths[1] {
                let row = widths[0] * (y + widths[1] * z);
                for x in 0..widths[0] {
                    let at = [
                        x as i64 + offset[0],
                        y as i64 + offset[1],
                        z as i64 + offset[2],
                    ];
                    if at.iter().any(|value| *value < 0) {
                        continue;
                    }
                    let at = [at[0] as usize, at[1] as usize, at[2] as usize];
                    if at[0] >= dims[0] as usize
                        || at[1] >= dims[1] as usize
                        || at[2] >= dims[2] as usize
                    {
                        continue;
                    }
                    let slot = at[0] + dims[0] as usize * (at[1] + dims[1] as usize * at[2]);
                    output[slot] = data[row + x];
                }
            }
        }
        Ok(output)
    }
}

pub(crate) fn read_at(root: &Root, group: &str, frame: &Frame) -> Result<Labels, Error> {
    crate::zarr::spatial::validate_namespace(root, group)?;
    let labels_group = crate::zarr::hcs::join(group, "labels");
    recover(root, &labels_group)?;
    let readable = root.readable();
    if !present(&readable, &labels_group)? {
        return Ok(Labels::empty());
    }
    let opened = Group::open(root.listable(), &labels_group).map_err(|error| Error::Open {
        path: root.tag(&labels_group),
        detail: error.to_string(),
    })?;
    let names = names(&root.tag(&labels_group), opened.attributes())?;
    let mut images = Vec::with_capacity(names.len());
    for name in names {
        images.push(image(
            root,
            &labels_group,
            &name,
            readable.clone(),
            Some(frame),
        )?);
    }
    Ok(Labels { images })
}

fn recover(root: &Root, group: &str) -> Result<(), Error> {
    let Some(path) = root.path() else {
        return Ok(());
    };
    grana_file::recover_inside(&path.join(group.trim_start_matches('/'))).map_err(|error| {
        Error::Open {
            path: root.tag(group),
            detail: format!("failed to recover the label images: {error}"),
        }
    })
}

fn present(store: &Arc<dyn ReadableStorageTraits>, group: &str) -> Result<bool, Error> {
    for marker in MARKERS {
        let path = crate::zarr::hcs::join(group, marker);
        let key = StoreKey::new(path.trim_start_matches('/')).map_err(|error| Error::Open {
            path: group.to_string(),
            detail: error.to_string(),
        })?;
        let value = store.get(&key).map_err(|error| Error::Read {
            array: path.clone(),
            detail: error.to_string(),
        })?;
        if value.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn names(origin: &str, attributes: &Map<String, Value>) -> Result<Vec<String>, Error> {
    let fields = attributes
        .get("ome")
        .and_then(Value::as_object)
        .unwrap_or(attributes);
    let names = fields
        .get("labels")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .map(|name| {
                    name.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| Error::Metadata {
                            path: origin.to_string(),
                            detail: "a label name is not a string".to_string(),
                        })
                })
                .collect::<Result<Vec<_>, Error>>()
        })
        .transpose()?
        .unwrap_or_default();
    for name in &names {
        if name.is_empty()
            || name.starts_with('/')
            || name.ends_with('/')
            || name
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(Error::Metadata {
                path: origin.to_string(),
                detail: format!("the label image `{name}` is not a relative group path"),
            });
        }
    }
    Ok(names)
}

pub fn read_archive(path: &Path) -> Result<Labels, Error> {
    Labels::read_archive(path)
}

fn image(
    root: &Root,
    labels_group: &str,
    name: &str,
    store: Arc<dyn ReadableStorageTraits>,
    frame: Option<&Frame>,
) -> Result<Label, Error> {
    let group_path = crate::zarr::hcs::join(labels_group, name);
    let origin = root.tag(&group_path);
    let group = Group::open(root.listable(), &group_path).map_err(|error| Error::Open {
        path: origin.clone(),
        detail: error.to_string(),
    })?;
    let metadata = metadata::parse(root, &group_path, group.attributes()).map_err(|error| {
        Error::Metadata {
            path: origin.clone(),
            detail: error.to_string(),
        }
    })?;
    let mut frames = None;
    let mut levels = Vec::with_capacity(metadata.datasets.len());
    for dataset in metadata.datasets.iter() {
        let opened = crate::zarr::hcs::join(&group_path, &dataset.path);
        let array = Array::open(store.clone(), &opened).map_err(|error| Error::Open {
            path: origin.clone(),
            detail: error.to_string(),
        })?;
        let kind = kind(&origin, &array)?;
        let mut layout =
            axes::layout(&metadata.axes, array.shape(), dataset).map_err(|detail| {
                Error::Metadata {
                    path: origin.clone(),
                    detail,
                }
            })?;
        if !dataset.placed {
            let frame = frame.ok_or_else(|| Error::Unsupported {
                path: origin.clone(),
                detail: "a standalone label image places every resolution level".to_string(),
            })?;
            let parent = frame
                .parent(layout.extent)
                .map_err(|detail| Error::Metadata {
                    path: origin.clone(),
                    detail,
                })?;
            layout.columns = parent.columns;
            layout.origin = parent.origin;
        }
        if layout.channel_count() != 1 {
            return Err(Error::Unsupported {
                path: origin.clone(),
                detail: "a label image holds a single channel".to_string(),
            });
        }
        match frames {
            None => frames = Some(layout.frame_count()),
            Some(known) if known != layout.frame_count() => {
                return Err(Error::Unsupported {
                    path: origin.clone(),
                    detail: "the resolution levels disagree on the frame count".to_string(),
                });
            }
            Some(_) => {}
        }
        background(&opened, &array, kind)?;
        levels.push(LevelArray {
            path: opened.clone(),
            array: Arc::new(array),
            layout,
            kind,
        });
    }
    if levels.is_empty() {
        return Err(Error::Metadata {
            path: origin,
            detail: "the label image has no resolution level".to_string(),
        });
    }
    if !ordered(&levels) {
        return Err(Error::Unsupported {
            path: origin,
            detail: "the label levels are not ordered from fine to coarse".to_string(),
        });
    }
    let layouts = levels
        .iter()
        .map(|level| level.layout.clone())
        .collect::<Vec<_>>();
    let geometry = match frame {
        Some(frame) => frame.place(&layouts),
        None => crate::zarr::frame::levels(&layouts).map(|(levels, _)| levels),
    }
    .map_err(|detail| Error::Unsupported {
        path: origin.clone(),
        detail,
    })?;
    Ok(Label {
        origin,
        name: name.to_string(),
        frames: frames.expect("a label image has a level"),
        levels,
        geometry,
    })
}

fn ordered(levels: &[LevelArray]) -> bool {
    levels.windows(2).all(|pair| {
        let fine = &pair[0].layout;
        let coarse = &pair[1].layout;
        let (fine_extent, coarse_extent) = (fine.extent, coarse.extent);
        let (fine_spacing, coarse_spacing) = (fine.voxel(), coarse.voxel());
        fine_extent.x() >= coarse_extent.x()
            && fine_extent.y() >= coarse_extent.y()
            && fine_extent.z() >= coarse_extent.z()
            && fine_spacing[0] <= coarse_spacing[0]
            && fine_spacing[1] <= coarse_spacing[1]
            && fine_spacing[2] <= coarse_spacing[2]
    })
}

fn kind(origin: &str, array: &Array<dyn ReadableStorageTraits>) -> Result<Kind, Error> {
    let data_type: DataType = array.data_type().clone();
    if data_type == uint8() {
        Ok(Kind::U8)
    } else if data_type == uint16() {
        Ok(Kind::U16)
    } else if data_type == uint32() {
        Ok(Kind::U32)
    } else if data_type == uint64() {
        Ok(Kind::U64)
    } else if data_type == int8() {
        Ok(Kind::I8)
    } else if data_type == int16() {
        Ok(Kind::I16)
    } else if data_type == int32() {
        Ok(Kind::I32)
    } else if data_type == int64() {
        Ok(Kind::I64)
    } else if data_type == bool_type() {
        Ok(Kind::Bool)
    } else {
        Err(Error::Unsupported {
            path: origin.to_string(),
            detail: format!("the label data type `{data_type}` is not an integer label type"),
        })
    }
}

fn background(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
    kind: Kind,
) -> Result<u32, Error> {
    let bytes = array.fill_value().as_ne_bytes();
    let width = match kind {
        Kind::U8 | Kind::I8 | Kind::Bool => 1,
        Kind::U16 | Kind::I16 => 2,
        Kind::U32 | Kind::I32 => 4,
        Kind::U64 | Kind::I64 => 8,
    };
    if bytes.len() != width {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: "the label fill value does not hold one sample of the label data type"
                .to_string(),
        });
    }
    let value: i128 = match kind {
        Kind::U8 => i128::from(bytes[0]),
        Kind::U16 => i128::from(u16::from_ne_bytes(bytes.try_into().expect("two bytes"))),
        Kind::U32 => i128::from(u32::from_ne_bytes(bytes.try_into().expect("four bytes"))),
        Kind::U64 => i128::from(u64::from_ne_bytes(bytes.try_into().expect("eight bytes"))),
        Kind::I8 => i128::from(bytes[0] as i8),
        Kind::I16 => i128::from(i16::from_ne_bytes(bytes.try_into().expect("two bytes"))),
        Kind::I32 => i128::from(i32::from_ne_bytes(bytes.try_into().expect("four bytes"))),
        Kind::I64 => i128::from(i64::from_ne_bytes(bytes.try_into().expect("eight bytes"))),
        Kind::Bool => i128::from(u8::from(bytes[0] != 0)),
    };
    u32::try_from(value).map_err(|_| Error::Unsupported {
        path: path.to_string(),
        detail: format!("the label fill value {value} is not an addressable label"),
    })
}

fn retrieve(
    array: &Array<dyn ReadableStorageTraits>,
    subset: &ArraySubset,
    path: &str,
    kind: Kind,
) -> Result<Vec<u32>, Error> {
    let mut read = |error: zarrs::array::ArrayError| Error::Read {
        array: path.to_string(),
        detail: error.to_string(),
    };
    match kind {
        Kind::U8 => Ok(array
            .retrieve_array_subset::<Vec<u8>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(u32::from)
            .collect()),
        Kind::U16 => Ok(array
            .retrieve_array_subset::<Vec<u16>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(u32::from)
            .collect()),
        Kind::U32 => Ok(array
            .retrieve_array_subset::<Vec<u32>>(subset)
            .map_err(&mut read)?),
        Kind::U64 => array
            .retrieve_array_subset::<Vec<u64>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(|value| widen(path, i128::from(value)))
            .collect(),
        Kind::I8 => array
            .retrieve_array_subset::<Vec<i8>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(|value| widen(path, i128::from(value)))
            .collect(),
        Kind::I16 => array
            .retrieve_array_subset::<Vec<i16>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(|value| widen(path, i128::from(value)))
            .collect(),
        Kind::I32 => array
            .retrieve_array_subset::<Vec<i32>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(|value| widen(path, i128::from(value)))
            .collect(),
        Kind::I64 => array
            .retrieve_array_subset::<Vec<i64>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(|value| widen(path, i128::from(value)))
            .collect(),
        Kind::Bool => Ok(array
            .retrieve_array_subset::<Vec<bool>>(subset)
            .map_err(&mut read)?
            .into_iter()
            .map(u32::from)
            .collect()),
    }
}

fn widen(path: &str, value: i128) -> Result<u32, Error> {
    u32::try_from(value).map_err(|_| Error::Read {
        array: path.to_string(),
        detail: format!("the label {value} is outside the addressable range"),
    })
}

#[cfg(test)]
mod tests {
    use grana_sync::Cancel;
    use zarrs::array::{ArrayBuilder, FillValue};
    use zarrs::filesystem::FilesystemStore;

    use super::*;

    fn label_array(
        name: &str,
        data_type: DataType,
        fill: FillValue,
    ) -> Array<dyn ReadableStorageTraits> {
        let directory = std::env::temp_dir().join(format!("grana-zarr-label-{name}"));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the fixture directory is created");
        let store: Arc<dyn ReadableStorageTraits> =
            Arc::new(FilesystemStore::new(&directory).expect("the fixture store opens"));
        ArrayBuilder::new(vec![4], vec![4], data_type, fill)
            .build(store, "/0")
            .expect("the fixture array builds")
    }

    fn subset() -> ArraySubset {
        let ranges: Vec<std::ops::Range<u64>> = (0..1).map(|_| 0..4).collect();
        ArraySubset::new_with_ranges(&ranges)
    }

    #[test]
    fn int64_labels_read_with_their_fill_as_background() {
        let array = label_array("i64", int64(), FillValue::from(5_i64));
        assert_eq!(
            kind("labels", &array).expect("int64 is a label type"),
            Kind::I64
        );
        assert_eq!(background("labels", &array, Kind::I64).expect("fills"), 5);
        assert_eq!(
            retrieve(&array, &subset(), "labels", Kind::I64).expect("fills read"),
            vec![5; 4]
        );
    }

    #[test]
    fn negative_labels_are_rejected_instead_of_clamped() {
        let array = label_array("i16-neg", int16(), FillValue::from(-1_i16));
        assert!(background("labels", &array, Kind::I16).is_err());
        assert!(retrieve(&array, &subset(), "labels", Kind::I16).is_err());
    }

    #[test]
    fn overflowing_labels_are_rejected() {
        let array = label_array("u64-max", uint64(), FillValue::from(u64::MAX));
        assert!(background("labels", &array, Kind::U64).is_err());
        assert!(retrieve(&array, &subset(), "labels", Kind::U64).is_err());
    }

    #[test]
    fn a_label_archive_round_trips_every_level_and_frame() {
        let path =
            std::env::temp_dir().join(format!("grana-zarr-label-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let levels = [
            Level::new(
                grana_volume::Extent::new(8, 6, 4),
                grana_volume::Spacing::new(0.5, 0.25, 1.0),
            ),
            Level::new(
                grana_volume::Extent::new(4, 3, 2),
                grana_volume::Spacing::new(1.0, 0.5, 2.0),
            ),
        ];
        let frames = [0, 1];
        let cancel = Cancel::new();
        let properties = [
            (1, "cell 1".to_string()),
            (2, "cell 2".to_string()),
            (3, "cell 3".to_string()),
        ];
        let fill =
            |level: usize, time: u32, origin: [u32; 3], extent: [u32; 3], data: &mut [u32]| {
                for z in 0..extent[2] {
                    for y in 0..extent[1] {
                        for x in 0..extent[0] {
                            let value = (origin[0]
                                + x
                                + 3 * (origin[1] + y)
                                + 7 * (origin[2] + z)
                                + 11 * time
                                + 13 * level as u32)
                                % 4;
                            let slot = (x + extent[0] * (y + extent[1] * z)) as usize;
                            data[slot] = value;
                        }
                    }
                }
                Ok(())
            };
        let mut progress = |_: usize, _: usize| {};
        crate::zarr::label::write_archive(
            &path,
            crate::zarr::label::ArchiveSpec {
                levels: &levels,
                frames: 2,
                interval: 1.5,
                calibration: grana_volume::Calibration::Declared,
                placement: [0.0; 3],
                label: crate::zarr::label::LabelSpec {
                    name: "cells",
                    frames: &frames,
                    labels: 3,
                    color: [1.0, 0.25, 0.5],
                    opacity: 0.75,
                    properties: &properties,
                    fill: &fill,
                    cancel: &cancel,
                    progress: &mut progress,
                },
            },
        )
        .expect("the label archive writes");
        let labels = read_archive(&path).expect("the label archive reads");
        assert_eq!(labels.images().len(), 1);
        let label = &labels.images()[0];
        assert_eq!(label.name(), "cells");
        assert_eq!(label.frames(), 2);
        assert_eq!(label.level_count(), levels.len());
        for (level, expected) in levels.iter().enumerate() {
            let geometry = label.level(level).expect("every level reads");
            assert_eq!(geometry.extent(), expected.extent());
            let spacing = geometry.spacing();
            let target = expected.spacing();
            assert!((spacing.x() - target.x()).abs() < 1.0e-4);
            assert!((spacing.y() - target.y()).abs() < 1.0e-4);
            assert!((spacing.z() - target.z()).abs() < 1.0e-4);
            let extent = geometry.extent();
            for time in frames {
                let expected_values = (0..expected.extent().z())
                    .flat_map(|z| {
                        (0..expected.extent().y()).flat_map(move |y| {
                            let time = time;
                            let level = level;
                            (0..expected.extent().x()).map(move |x| {
                                (x + 3 * y + 7 * z + 11 * time + 13 * level as u32) % 4
                            })
                        })
                    })
                    .collect::<Vec<_>>();
                let values = label
                    .read(
                        time,
                        level,
                        &[0..extent.x(), 0..extent.y(), 0..extent.z()],
                        [0; 3],
                    )
                    .expect("the archived voxels read");
                assert_eq!(values, expected_values);
            }
        }
        let _ = std::fs::remove_dir_all(&path);
    }
}
