use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

use grana_volume::{
    Calibration, Census, ChannelInfo, Extent, Level, Pyramid, Spacing, VoxelData, name_of, tint_of,
};

use crate::mrc::Error;
use crate::mrc::codec::{Kind, Spec, convert_row};
use crate::mrc::header::{EXTENSIONS, HEADER_LEN, Header, Layout, has_map_id, looks_like};
use crate::mrc::store::Store;

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const BLUE: [f32; 3] = [0.0, 0.0, 1.0];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    extent: Extent,
    channels: usize,
    frames: u32,
    name: Option<String>,
}

impl Scene {
    fn new(extent: Extent, channels: usize, frames: u32, name: Option<String>) -> Self {
        Self {
            extent,
            channels,
            frames,
            name,
        }
    }

    pub fn extent(&self) -> Extent {
        self.extent
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

pub struct Image {
    path: PathBuf,
    name: String,
    scenes: Vec<Scene>,
    pyramid: Pyramid,
    store: Store,
    header: Header,
    spec: Spec,
    views: Vec<u32>,
}

pub fn is_mrc(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; HEADER_LEN];
    let mut filled = 0;
    while filled < head.len() {
        match file.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return false,
        }
    }
    let head = &head[..filled];
    looks_like(head)
        && (has_map_id(head)
            || path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    EXTENSIONS
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(extension))
                }))
}

pub fn scenes(path: &Path) -> Result<Vec<Scene>, Error> {
    let (_store, header) = opened(path)?;
    Ok(vec![scene_of(path, &header)?])
}

pub fn scene_count(path: &Path) -> Result<usize, Error> {
    Ok(scenes(path)?.len())
}

pub fn dataset_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("dataset")
        .to_string()
}

fn opened(path: &Path) -> Result<(Store, Header), Error> {
    let store = Store::open(crate::error::Format::Mrc, path)?;
    if store.length() < HEADER_LEN as u64 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Mrc,
            path,
            format!(
                "the file is {} bytes, shorter than the 1024-byte MRC header",
                store.length()
            ),
        ));
    }
    let head = store.read(0, HEADER_LEN)?;
    let header = Header::parse(&head, path)?;
    Ok((store, header))
}

fn scene_of(path: &Path, header: &Header) -> Result<Scene, Error> {
    let (size_z, size_t) = header.sizes();
    let extent = Extent::checked(header.nx, header.ny, size_z).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Mrc,
            path,
            "the image extent is outside the supported range",
        )
    })?;
    let channels = if header.mode == crate::mrc::header::Mode::Rgb8 {
        3
    } else {
        1
    };
    Ok(Scene::new(extent, channels, size_t.max(1), None))
}

impl Image {
    pub fn open(path: &Path, series: usize) -> Result<Self, Error> {
        let (store, header) = opened(path)?;
        if series > 0 {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Mrc,
                path,
                format!("the file holds 1 image but image {series} was requested"),
            ));
        }
        let spec = Spec::of(&header, path)?;
        let section = spec.section_bytes(&header).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Mrc,
                path,
                "the MRC section size overflows the supported range",
            )
        })?;
        let needed = u64::from(header.nz)
            .checked_mul(section)
            .and_then(|data| header.data_offset().checked_add(data));
        match needed {
            Some(need) if need <= store.length() => {}
            Some(need) => {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Mrc,
                    path,
                    format!(
                        "the file holds {} bytes but the header describes {need}",
                        store.length()
                    ),
                ));
            }
            None => {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Mrc,
                    path,
                    "the MRC data size overflows the supported range",
                ));
            }
        }
        let (size_z, size_t) = header.sizes();
        let extent = Extent::checked(header.nx, header.ny, size_z).ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Mrc,
                path,
                "the image extent is outside the supported range",
            )
        })?;
        let views: Vec<u32> = (0..spec.samples).collect();
        let size_t = size_t.max(1);
        let mut channels = Vec::with_capacity(views.len());
        for (index, sample) in views.iter().enumerate() {
            let mut census = Census::of(extent, size_t);
            let measured = census.measure(None, |time, ranges| {
                pixels(&store, &header, spec, time, *sample, &ranges)
            })?;
            let (name, tint) = if spec.samples <= 1 {
                (name_of(0), tint_of(index as u32))
            } else {
                let (suffix, tint) = match sample {
                    0 => ("Red", RED),
                    1 => ("Green", GREEN),
                    _ => ("Blue", BLUE),
                };
                (format!("{} {suffix}", name_of(0)), tint)
            };
            channels.push(ChannelInfo::measured(name, tint, measured, spec.format));
        }
        let (spacing, calibration) = spacing_of(&header, size_z);
        let pyramid = Pyramid::new(
            vec![Level::new(extent, spacing)],
            1,
            channels,
            size_t,
            1.0,
            calibration,
        );
        let scene = scene_of(path, &header)?;
        Ok(Self {
            path: path.to_path_buf(),
            name: dataset_name(path),
            scenes: vec![scene],
            pyramid,
            store,
            header,
            spec,
            views,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn stamp(&self) -> u64 {
        self.store.identity()
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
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
        self.validate(time, level, channel, &x, &y, &z)?;
        let sample = self.views[channel];
        pixels(
            &self.store,
            &self.header,
            self.spec,
            time,
            sample,
            &[x, y, z],
        )
    }

    fn validate(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        x: &Range<u32>,
        y: &Range<u32>,
        z: &Range<u32>,
    ) -> Result<(), Error> {
        if level >= self.pyramid.level_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Mrc,
                &self.path,
                "the requested resolution level does not exist",
            ));
        }
        if time >= self.pyramid.frame_count() {
            return Err(crate::error::Error::region(
                crate::error::Format::Mrc,
                &self.path,
                "the requested frame does not exist",
            ));
        }
        if channel >= self.views.len() {
            return Err(crate::error::Error::region(
                crate::error::Format::Mrc,
                &self.path,
                "the requested channel does not exist",
            ));
        }
        let extent = self.pyramid.level(0).extent();
        let inside = x.start < x.end
            && x.end <= extent.x()
            && y.start < y.end
            && y.end <= extent.y()
            && z.start < z.end
            && z.end <= extent.z();
        if !inside {
            return Err(crate::error::Error::region(
                crate::error::Format::Mrc,
                &self.path,
                "the region lies outside the image extent",
            ));
        }
        Ok(())
    }
}

fn pixels(
    store: &Store,
    header: &Header,
    spec: Spec,
    time: u32,
    sample: u32,
    ranges: &[Range<u32>; 3],
) -> Result<VoxelData, Error> {
    let path = store.path();
    let dimensions = [
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    ];
    let out_bps = spec.format.bytes();
    let voxels = grana_volume::voxel_count(dimensions, out_bps).ok_or_else(|| {
        crate::error::Error::region(
            crate::error::Format::Mrc,
            path,
            "the requested region exceeds the voxel budget",
        )
    })?;
    let total = voxels.checked_mul(out_bps).ok_or_else(|| {
        crate::error::Error::region(
            crate::error::Format::Mrc,
            path,
            "the requested region exceeds the voxel budget",
        )
    })?;
    let mut out = vec![0u8; total];
    let width = dimensions[0] as usize;
    let height = dimensions[1] as usize;
    let row_bytes = spec.row_bytes(header.nx);
    let section = spec.section_bytes(header).ok_or_else(|| {
        crate::error::Error::read(
            crate::error::Format::Mrc,
            path,
            "the MRC section size overflows the supported range",
        )
    })?;
    let (size_z, _) = header.sizes();
    let out_row = width * out_bps;
    let slice_bytes = out_row * height;
    let (window_at, window_len) = match spec.kind {
        Kind::Packed => (
            u64::from(ranges[0].start / 2),
            (ranges[0].end.div_ceil(2) - ranges[0].start / 2) as usize,
        ),
        _ => (
            u64::from(ranges[0].start) * spec.stored * u64::from(spec.samples),
            width * spec.stored as usize * spec.samples as usize,
        ),
    };
    let mut scratch = vec![0u8; window_len];
    for (depth_index, depth) in ranges[2].clone().enumerate() {
        let section_index = u64::from(time) * u64::from(size_z) + u64::from(depth);
        let base = header
            .data_offset()
            .checked_add(section_index.checked_mul(section).ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Mrc,
                    path,
                    "the MRC section address overflows",
                )
            })?)
            .ok_or_else(|| {
                crate::error::Error::read(
                    crate::error::Format::Mrc,
                    path,
                    "the MRC section address overflows",
                )
            })?;
        for (row_index, line) in ranges[1].clone().enumerate() {
            let row_at = base + u64::from(line) * row_bytes + window_at;
            store.read_into(&mut scratch, row_at)?;
            let zero = depth_index * slice_bytes + row_index * out_row;
            match spec.kind {
                Kind::Packed => {
                    let first_byte = (ranges[0].start / 2) as usize;
                    for (column, x) in ranges[0].clone().enumerate() {
                        let byte = scratch[(x / 2) as usize - first_byte];
                        out[zero + column] = if x % 2 == 0 { byte & 0x0f } else { byte >> 4 };
                    }
                }
                _ => convert_row(
                    spec,
                    header.big_endian(),
                    sample,
                    &scratch,
                    &mut out[zero..zero + out_row],
                ),
            }
        }
    }
    Ok(VoxelData::reinterpret(spec.format, &out))
}

fn spacing_of(header: &Header, size_z: u32) -> (Spacing, Calibration) {
    let steps = header.steps_micrometres();
    let positive = |value: Option<f32>| value.filter(|value| value.is_finite() && *value > 0.0);
    let Some(x) = positive(steps[0]) else {
        return (Spacing::new(1.0, 1.0, 1.0), Calibration::Uncalibrated);
    };
    let y = positive(steps[1]).unwrap_or(x);
    let z = if header.layout() == Layout::ImageStack {
        None
    } else {
        positive(steps[2])
    };
    match z {
        Some(z) => (Spacing::new(x, y, z), Calibration::Recorded),
        None if size_z > 1 => (Spacing::new(x, y, x), Calibration::Assumed),
        None => (Spacing::new(x, y, x), Calibration::Recorded),
    }
}
