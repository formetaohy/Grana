use std::ops::Range;
use std::path::{Path, PathBuf};

use grana_volume::{
    Calibration, Census, ChannelInfo, Extent, Level, Pyramid, Spacing, VoxelData, VoxelFormat,
    name_of, tint_of,
};
use grana_warp::Warp;
use hdf5_pure::{Datatype, File as H5File};

use crate::bdv::Error;
use crate::bdv::xml::{Setup, SpimData};

#[derive(Clone, Debug)]
pub struct Scene {
    name: Option<String>,
    extent: Extent,
    channels: u32,
    frames: u32,
}

impl Scene {
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> u32 {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }
}

#[derive(Debug)]
pub struct Image {
    path: PathBuf,
    hdf5_path: PathBuf,
    file: H5File,
    setups: Vec<Setup>,
    timepoints: Vec<u32>,
    selected: usize,
    levels: Vec<Vec<[u32; 3]>>,
    format: VoxelFormat,
    pyramid: Pyramid,
    warps: Vec<Warp>,
    scenes: Vec<Scene>,
    name: String,
    stamp: u64,
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        let data = crate::bdv::xml::parse(path)?;
        if series >= data.setups.len() {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Bdv,
                path,
                format!(
                    "the dataset holds {} views and view {series} was requested",
                    data.setups.len()
                ),
            ));
        }
        let hdf5_path = resolve(path, &data);
        let file = H5File::open(&hdf5_path).map_err(|error| {
            crate::error::Error::open(crate::error::Format::Bdv, &hdf5_path, error.to_string())
        })?;
        let mut levels: Vec<Vec<[u32; 3]>> = Vec::with_capacity(data.setups.len());
        let mut format: Option<VoxelFormat> = None;
        for setup in &data.setups {
            let mut held = Vec::new();
            for (index, time) in data.timepoints.iter().enumerate() {
                let mut level = 0usize;
                loop {
                    let name = dataset_name(*time, setup.id, level);
                    let probed = probe(&file, &hdf5_path, &name)?;
                    match probed {
                        Some((dims, datatype)) => {
                            let found = voxel_format(&datatype).ok_or_else(|| {
                                crate::error::Error::metadata(
                                    crate::error::Format::Bdv,
                                    &hdf5_path,
                                    format!(
                                        "the dataset `{name}` holds a voxel type grana cannot read"
                                    ),
                                )
                            })?;
                            match format {
                                None => format = Some(found),
                                Some(known) if known != found => {
                                    return Err(crate::error::Error::metadata(
                                        crate::error::Format::Bdv,
                                        &hdf5_path,
                                        format!(
                                            "the dataset `{name}` disagrees with the other views on the voxel type"
                                        ),
                                    ));
                                }
                                _ => {}
                            }
                            if index == 0 {
                                held.push(dims);
                            } else if held.get(level) != Some(&dims) {
                                return Err(crate::error::Error::metadata(
                                    crate::error::Format::Bdv,
                                    &hdf5_path,
                                    format!(
                                        "the dataset `{name}` disagrees with the other timepoints on its size"
                                    ),
                                ));
                            }
                        }
                        None if level == 0 => {
                            return Err(crate::error::Error::metadata(
                                crate::error::Format::Bdv,
                                &hdf5_path,
                                format!(
                                    "the view at timepoint {time} setup {} names no image data",
                                    setup.id
                                ),
                            ));
                        }
                        None if index == 0 => break,
                        None => {
                            return Err(crate::error::Error::metadata(
                                crate::error::Format::Bdv,
                                &hdf5_path,
                                format!(
                                    "the view at timepoint {time} setup {} stops at level {} where the other timepoints continue",
                                    setup.id,
                                    level - 1
                                ),
                            ));
                        }
                    }
                    level += 1;
                }
            }
            levels.push(held);
        }
        let format = format.expect("a BDV dataset holds at least one view");
        let setup = &data.setups[series];
        let voxel = setup.voxel.unwrap_or([1.0, 1.0, 1.0]);
        let calibration = if setup.voxel.is_some() {
            Calibration::Recorded
        } else {
            Calibration::Uncalibrated
        };
        let level_list = levels_of(&levels[series], voxel);
        let extent = level_list[0].extent();
        let frames = data.timepoints.len() as u32;
        let mut census = Census::of(extent, frames);
        let held_file = &file;
        let setup_id = setup.id;
        let timepoints = &data.timepoints;
        let reference = data.setups[0].voxel.unwrap_or([1.0, 1.0, 1.0]);
        let warps = timepoints
            .iter()
            .map(|timepoint| {
                if data.registrations.is_empty() {
                    return Ok(Warp::IDENTITY);
                }
                let registration = data
                    .registrations
                    .iter()
                    .find(|held| held.timepoint == *timepoint && held.setup == setup_id)
                    .ok_or_else(|| {
                        crate::error::Error::metadata(
                            crate::error::Format::Bdv,
                            path,
                            format!(
                                "the view at timepoint {timepoint} setup {setup_id} carries no registration"
                            ),
                        )
                    })?;
                registration.warp(voxel, reference).ok_or_else(|| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!(
                            "the registration of the view at timepoint {timepoint} setup {setup_id} is not invertible"
                        ),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let measured = census.measure(None, |time, ranges| {
            let name = dataset_name(timepoints[time as usize], setup_id, 0);
            let rows = rows(
                held_file,
                &hdf5_path,
                &name,
                format,
                ranges[2].start,
                ranges[2].len() as u64,
            )?;
            Ok(slice_rows(&rows, levels[series][0], &ranges))
        })?;
        let channel_name = data
            .channel_name(setup.channel_id())
            .map(str::to_string)
            .or_else(|| setup.name.clone())
            .or_else(|| setup.channel.map(|held| format!("channel {held}")))
            .unwrap_or_else(|| name_of(0));
        let channels = vec![ChannelInfo::measured(
            channel_name,
            tint_of(0),
            measured,
            format,
        )];
        let pyramid = Pyramid::new(
            level_list,
            levels[series].len(),
            channels,
            frames,
            1.0,
            calibration,
        );
        let scenes = data
            .setups
            .iter()
            .zip(&levels)
            .map(|(held, dims)| Scene {
                name: held.name.clone(),
                extent: Extent::new(dims[0][0], dims[0][1], dims[0][2]),
                channels: 1,
                frames,
            })
            .collect();
        let stamp = stamp_of(path) ^ stamp_of(&hdf5_path).rotate_left(23);
        Ok(Self {
            path: path.to_path_buf(),
            hdf5_path,
            file,
            setups: data.setups,
            timepoints: data.timepoints,
            selected: series,
            levels,
            format,
            pyramid,
            warps,
            scenes,
            name: dataset_name_of(path),
            stamp,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.stamp
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn warp(&self, time: u32) -> &Warp {
        &self.warps[time as usize]
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<VoxelData, Error> {
        if channel != 0 {
            return Err(crate::error::Error::region(
                crate::error::Format::Bdv,
                &self.path,
                "the requested channel does not exist",
            ));
        }
        if time as usize >= self.timepoints.len() {
            return Err(crate::error::Error::region(
                crate::error::Format::Bdv,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        let dims = self.levels[self.selected].get(level).ok_or_else(|| {
            crate::error::Error::region(
                crate::error::Format::Bdv,
                &self.path,
                "the requested resolution level does not exist",
            )
        })?;
        let ranges = [&x, &y, &z];
        for (axis, range) in ranges.iter().enumerate() {
            if range.start >= range.end || range.end > dims[axis] {
                return Err(crate::error::Error::region(
                    crate::error::Format::Bdv,
                    &self.path,
                    "the requested region lies outside the image",
                ));
            }
        }
        let name = dataset_name(
            self.timepoints[time as usize],
            self.setups[self.selected].id,
            level,
        );
        let rows = rows(
            &self.file,
            &self.hdf5_path,
            &name,
            self.format,
            z.start,
            z.len() as u64,
        )?;
        Ok(slice_rows(&rows, *dims, &[x, y, z]))
    }
}

fn dataset_name(timepoint: u32, setup: u32, level: usize) -> String {
    format!("t{timepoint:05}/s{setup:02}/{level}/cells")
}

pub(crate) fn resolve(xml_path: &Path, data: &SpimData) -> PathBuf {
    let target = PathBuf::from(&data.hdf5);
    if target.is_absolute() {
        return target;
    }
    let directory = xml_path.parent().unwrap_or(Path::new("."));
    directory.join(&data.base).join(target)
}

pub(crate) fn probe(
    file: &H5File,
    hdf5_path: &Path,
    name: &str,
) -> Result<Option<([u32; 3], Datatype)>, Error> {
    let dataset = match file.dataset(name) {
        Ok(held) => held,
        Err(_) => return Ok(None),
    };
    let shape = dataset.shape().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Bdv,
            hdf5_path,
            format!("{name}: {error}"),
        )
    })?;
    if shape.len() != 3 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            hdf5_path,
            format!(
                "the dataset `{name}` holds {} dimensions, not three",
                shape.len()
            ),
        ));
    }
    let mut dims = [0u32; 3];
    for (axis, extent) in shape.iter().enumerate() {
        dims[axis] = u32::try_from(*extent).map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Bdv,
                hdf5_path,
                format!("the dataset `{name}` is too large to address"),
            )
        })?;
        if dims[axis] == 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                hdf5_path,
                format!("the dataset `{name}` is empty along an axis"),
            ));
        }
    }
    let datatype = dataset.datatype().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Bdv,
            hdf5_path,
            format!("{name}: {error}"),
        )
    })?;
    Ok(Some(([dims[2], dims[1], dims[0]], datatype)))
}

pub(crate) fn voxel_format(datatype: &Datatype) -> Option<VoxelFormat> {
    match datatype {
        Datatype::FixedPoint { size, layout, .. } => match (size, layout.signed) {
            (1, false) => Some(VoxelFormat::U8),
            (1, true) => Some(VoxelFormat::I8),
            (2, false) => Some(VoxelFormat::U16),
            (2, true) => Some(VoxelFormat::I16),
            (4, false) => Some(VoxelFormat::U32),
            (4, true) => Some(VoxelFormat::I32),
            (8, false) => Some(VoxelFormat::U64),
            (8, true) => Some(VoxelFormat::I64),
            _ => None,
        },
        Datatype::FloatingPoint { size, .. } => match size {
            4 => Some(VoxelFormat::F32),
            8 => Some(VoxelFormat::F64),
            _ => None,
        },
        _ => None,
    }
}

fn levels_of(dims: &[[u32; 3]], voxel: [f64; 3]) -> Vec<Level> {
    let base = dims[0];
    dims.iter()
        .map(|held| {
            let spacing = [0, 1, 2]
                .map(|axis| (voxel[axis] * f64::from(base[axis]) / f64::from(held[axis])) as f32);
            Level::new(
                Extent::new(held[0], held[1], held[2]),
                Spacing::new(spacing[0], spacing[1], spacing[2]),
            )
        })
        .collect()
}

fn rows(
    file: &H5File,
    hdf5_path: &Path,
    name: &str,
    format: VoxelFormat,
    start: u32,
    count: u64,
) -> Result<VoxelData, Error> {
    let dataset = file.dataset(name).map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Bdv,
            hdf5_path,
            format!("{name}: {error}"),
        )
    })?;
    let read = |error: hdf5_pure::Error| {
        crate::error::Error::read(
            crate::error::Format::Bdv,
            hdf5_path,
            format!("{name}: {error}"),
        )
    };
    let held = match format {
        VoxelFormat::U8 => VoxelData::U8(
            dataset
                .read_u8_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::U16 => VoxelData::U16(
            dataset
                .read_u16_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::U32 => VoxelData::U32(
            dataset
                .read_u32_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::U64 => VoxelData::U64(
            dataset
                .read_u64_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::I8 => VoxelData::I8(
            dataset
                .read_i8_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::I16 => VoxelData::I16(
            dataset
                .read_i16_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::I32 => VoxelData::I32(
            dataset
                .read_i32_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::I64 => VoxelData::I64(
            dataset
                .read_i64_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::F32 => VoxelData::F32(
            dataset
                .read_f32_rows(u64::from(start), count)
                .map_err(read)?,
        ),
        VoxelFormat::F64 => VoxelData::F64(
            dataset
                .read_f64_rows(u64::from(start), count)
                .map_err(read)?,
        ),
    };
    Ok(held)
}

fn slice_rows(rows: &VoxelData, dims: [u32; 3], ranges: &[Range<u32>; 3]) -> VoxelData {
    fn slice<T: Copy>(rows: &[T], dims: [u32; 3], ranges: &[Range<u32>; 3]) -> Vec<T> {
        let width = dims[0] as usize;
        let plane = width * dims[1] as usize;
        let count = ranges[0].len() * ranges[1].len() * ranges[2].len();
        let mut held = Vec::with_capacity(count);
        for offset in 0..ranges[2].len() {
            for y in ranges[1].clone() {
                let base = offset * plane + y as usize * width + ranges[0].start as usize;
                held.extend_from_slice(&rows[base..base + ranges[0].len()]);
            }
        }
        held
    }
    match rows {
        VoxelData::U8(values) => VoxelData::U8(slice(values, dims, ranges)),
        VoxelData::U16(values) => VoxelData::U16(slice(values, dims, ranges)),
        VoxelData::U32(values) => VoxelData::U32(slice(values, dims, ranges)),
        VoxelData::U64(values) => VoxelData::U64(slice(values, dims, ranges)),
        VoxelData::I8(values) => VoxelData::I8(slice(values, dims, ranges)),
        VoxelData::I16(values) => VoxelData::I16(slice(values, dims, ranges)),
        VoxelData::I32(values) => VoxelData::I32(slice(values, dims, ranges)),
        VoxelData::I64(values) => VoxelData::I64(slice(values, dims, ranges)),
        VoxelData::F32(values) => VoxelData::F32(slice(values, dims, ranges)),
        VoxelData::F64(values) => VoxelData::F64(slice(values, dims, ranges)),
    }
}

fn stamp_of(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(metadata) => grana_file::identity(path, &metadata),
        Err(_) => 0,
    }
}

fn dataset_name_of(path: &Path) -> String {
    path.file_stem().map_or_else(
        || "BDV".to_string(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}
