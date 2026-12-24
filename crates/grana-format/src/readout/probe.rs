use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::core::region::Region;
use crate::core::{Dataset, ImageInfo, PixelType, Plane, PlaneIndex};
use grana_core::{Extent, Measured, VoxelData};

use crate::readout::error::Error;
use crate::readout::plane::{self, Key, View};

pub(crate) struct Probe<'a> {
    pub(crate) path: &'a Path,
    pub(crate) info: &'a ImageInfo,
    pub(crate) views: &'a [View],
    pub(crate) source: u64,
    pub(crate) frames: u32,
    pub(crate) regional: bool,
    pub(crate) selected: &'a [bool],
}

pub(crate) fn measure(
    dataset: &mut dyn Dataset,
    probe: Probe<'_>,
) -> Result<Vec<Option<Measured>>, Error> {
    let Probe {
        path,
        info,
        views,
        source,
        frames,
        regional,
        selected,
    } = probe;
    let extent = Extent::checked(info.size_x.max(1), info.size_y.max(1), info.size_z.max(1))
        .ok_or_else(|| {
            crate::error::Error::unsupported(
                crate::error::Format::Readout,
                path,
                "the image extent is outside the supported range",
            )
        })?;
    let mut ranges = Vec::with_capacity(views.len());
    for (index, view) in views.iter().enumerate() {
        if !selected.get(index).copied().unwrap_or(true) {
            ranges.push(None);
            continue;
        }
        let mut census = grana_core::Census::of(extent, frames.max(1));
        let sampled_times = census_times(frames);
        if regional {
            let mut blocks = Vec::new();
            for band in census.reads() {
                blocks.extend(band);
            }
            let mut planes = HashMap::new();
            for time in &sampled_times {
                for block in &blocks {
                    let key = region_key(*time, block);
                    if let std::collections::hash_map::Entry::Vacant(slot) = planes.entry(key) {
                        slot.insert(region_at(path, dataset, info, view, block, source, *time)?);
                    }
                }
            }
            let measured = census.measure(None, |time, block| {
                let plane = planes
                    .get(&region_key(time, &block))
                    .cloned()
                    .ok_or_else(|| {
                        crate::error::Error::read(
                            crate::error::Format::Readout,
                            path,
                            "the census requests a region it has not read",
                        )
                    })?;
                let shifted = [
                    0..block[0].end - block[0].start,
                    0..block[1].end - block[1].start,
                    block[2].clone(),
                ];
                Ok(samples(&plane, view.sample, &shifted))
            })?;
            ranges.push(Some(measured));
        } else {
            let depths = census
                .planes()
                .map(|blocks| blocks[0][2].start)
                .collect::<Vec<_>>();
            let mut planes = BTreeMap::new();
            for time in &sampled_times {
                for depth in &depths {
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        planes.entry((*time, *depth))
                    {
                        slot.insert(plane_at(path, dataset, info, view, *depth, source, *time)?);
                    }
                }
            }
            let measured = census.measure(None, |time, block| {
                let plane = planes
                    .get(&(time, block[2].start))
                    .cloned()
                    .ok_or_else(|| {
                        crate::error::Error::read(
                            crate::error::Format::Readout,
                            path,
                            "the census requests a plane it has not read",
                        )
                    })?;
                Ok(samples(&plane, view.sample, &block))
            })?;
            ranges.push(Some(measured));
        }
    }
    Ok(ranges)
}

fn census_times(frames: u32) -> Vec<u32> {
    let frames = frames.max(1);
    let samples = frames.min(4);
    if samples == 1 {
        return vec![0];
    }
    (0..samples)
        .map(|sample| (u64::from(sample) * u64::from(frames - 1) / u64::from(samples - 1)) as u32)
        .collect()
}

fn plane_at(
    path: &Path,
    dataset: &mut dyn Dataset,
    info: &ImageInfo,
    view: &View,
    depth: u32,
    source: u64,
    time: u32,
) -> Result<Arc<Plane>, Error> {
    let key = Key::plane(
        source,
        0,
        time,
        view.channel,
        depth,
        info.size_x,
        info.size_y,
    );
    plane::planes().load(key, || {
        let plane = dataset
            .read_plane(
                info.index,
                PlaneIndex {
                    c: view.channel,
                    z: depth,
                    t: time,
                },
            )
            .map_err(|error| {
                crate::error::Error::read(crate::error::Format::Readout, path, error.to_string())
            })?;
        if plane.data.len() != plane.expected_len() {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                path,
                "a censused plane holds an unexpected size",
            ));
        }
        if usize::try_from(plane.samples_per_pixel).map_or(true, |samples| view.sample >= samples) {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                path,
                "a censused plane lacks the declared samples",
            ));
        }
        Ok(plane)
    })
}

fn region_key(time: u32, block: &[Range<u32>; 3]) -> (u32, u32, u32, u32, u32, u32) {
    (
        time,
        block[0].start,
        block[0].end,
        block[1].start,
        block[1].end,
        block[2].start,
    )
}

fn region_at(
    path: &Path,
    dataset: &mut dyn Dataset,
    info: &ImageInfo,
    view: &View,
    block: &[Range<u32>; 3],
    source: u64,
    time: u32,
) -> Result<Arc<Plane>, Error> {
    let width = block[0].end - block[0].start;
    let height = block[1].end - block[1].start;
    let key = Key::window(
        source,
        0,
        time,
        view.channel,
        block[2].start,
        plane::Window::new(block[0].start, block[1].start, width, height),
    );
    plane::planes().load(key, || {
        let plane = dataset
            .read_region(
                info.index,
                PlaneIndex {
                    c: view.channel,
                    z: block[2].start,
                    t: time,
                },
                0,
                Region::new(block[0].start, block[1].start, width, height),
            )
            .map_err(|error| {
                crate::error::Error::read(crate::error::Format::Readout, path, error.to_string())
            })?;
        if plane.width != width || plane.height != height {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                path,
                "a censused region disagrees with the requested extent",
            ));
        }
        if plane.data.len() != plane.expected_len() {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                path,
                "a censused region holds an unexpected size",
            ));
        }
        if usize::try_from(plane.samples_per_pixel).map_or(true, |samples| view.sample >= samples) {
            return Err(crate::error::Error::read(
                crate::error::Format::Readout,
                path,
                "a censused region lacks the declared samples",
            ));
        }
        Ok(plane)
    })
}

fn samples(plane: &Plane, sample: usize, block: &[Range<u32>; 3]) -> VoxelData {
    let bytes = plane.pixel_type.bytes_per_sample();
    let row_bytes = plane.row_bytes();
    let x = block[0].start..block[0].end.min(plane.width);
    let y = block[1].start..block[1].end.min(plane.height);
    let mut values = Vec::with_capacity((x.end - x.start) as usize * (y.end - y.start) as usize);
    for line in y.start as usize..y.end as usize {
        let start = row_bytes * line;
        for column in x.start as usize..x.end as usize {
            values.push(decode(
                plane.pixel_type,
                &plane.data,
                start + (column * plane.samples_per_pixel as usize + sample) * bytes,
            ));
        }
    }
    VoxelData::F32(values)
}

fn decode(pixel: PixelType, data: &[u8], at: usize) -> f32 {
    match pixel {
        PixelType::Uint8 => f32::from(data[at]),
        PixelType::Uint16 => f32::from(u16::from_le_bytes([data[at], data[at + 1]])),
        PixelType::Float => {
            f32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
        }
        other => other.sample_f64(&data[at..]) as f32,
    }
}
