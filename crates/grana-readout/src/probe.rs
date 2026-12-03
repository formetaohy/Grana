use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use grana_volume::{Extent, Statistics, VoxelData};
use openreadout_core::{Dataset, ImageInfo, PixelType, Plane, PlaneIndex};

use crate::error::Error;
use crate::plane::{self, Key, View};

pub(crate) fn statistics(
    path: &Path,
    dataset: &mut dyn Dataset,
    info: &ImageInfo,
    views: &[View],
    source: u64,
) -> Result<Vec<Statistics>, Error> {
    let extent = Extent::new(info.size_x.max(1), info.size_y.max(1), info.size_z.max(1));
    let mut ranges = Vec::with_capacity(views.len());
    for view in views {
        let mut census = grana_volume::Census::of(extent, 1);
        let depths = census
            .planes()
            .map(|blocks| blocks[0][2].start)
            .collect::<Vec<_>>();
        let mut planes = BTreeMap::new();
        for depth in depths {
            if let std::collections::btree_map::Entry::Vacant(slot) = planes.entry(depth) {
                slot.insert(plane_at(path, dataset, info, view, depth, source)?);
            }
        }
        let measured = census.measure(None, |_, block| {
            let plane = planes
                .get(&block[2].start)
                .ok_or_else(|| Error::read(path, "the census requests a plane it has not read"))?;
            Ok(samples(plane, view.sample, &block))
        })?;
        ranges.push(measured.statistics());
    }
    Ok(ranges)
}

fn plane_at(
    path: &Path,
    dataset: &mut dyn Dataset,
    info: &ImageInfo,
    view: &View,
    depth: u32,
    source: u64,
) -> Result<Arc<Plane>, Error> {
    let key = Key {
        source,
        level: 0,
        time: 0,
        channel: view.channel,
        depth,
    };
    plane::shards().fetch(&key, || {
        let plane = dataset
            .read_plane(
                info.index,
                PlaneIndex {
                    c: view.channel,
                    z: depth,
                    t: 0,
                },
            )
            .map_err(|error| Error::read(path, error.to_string()))?;
        if plane.data.len() != plane.expected_len() {
            return Err(Error::read(
                path,
                "a censused plane holds an unexpected size",
            ));
        }
        if usize::try_from(plane.samples_per_pixel).map_or(true, |samples| view.sample >= samples) {
            return Err(Error::read(
                path,
                "a censused plane lacks the declared samples",
            ));
        }
        Ok(Arc::new(plane))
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
