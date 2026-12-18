use std::ops::Range;

use rayon::prelude::*;
use sha2::{Digest, Sha256};

use grana_volume::{Fingerprint, Pyramid};

use crate::{Error, Image};

const TILE_VOXELS: u64 = 1 << 20;

pub const FINGERPRINT_COVERAGE: &str =
    "all stored levels, channels and frames over their full extents";

impl Image {
    pub fn fingerprint(&self) -> Result<Fingerprint, Error> {
        match self.fingerprint_until(&|| false)? {
            Some(fingerprint) => Ok(fingerprint),
            None => unreachable!("a fingerprint scan that never stops always finishes"),
        }
    }

    pub fn fingerprint_until(
        &self,
        stop: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Option<Fingerprint>, Error> {
        let pyramid = self.pyramid();
        let threads =
            std::thread::available_parallelism().map_or(2, |count| (count.get() / 8).clamp(1, 4));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|index| format!("grana-fingerprint-{index}"))
            .build()
            .expect("the fingerprint pool starts");
        let mut hasher = Sha256::new();
        digest_pyramid(&mut hasher, pyramid);
        for level in 0..pyramid.stored() {
            integer(&mut hasher, level as u64);
            let extent = pyramid.level(level).extent();
            let tiles = extent.slabs(TILE_VOXELS);
            for frame in 0..pyramid.frame_count() {
                for channel in 0..pyramid.channel_count() {
                    if stop() {
                        return Ok(None);
                    }
                    let digests = if tiles.len() <= 1 {
                        tiles
                            .iter()
                            .map(|ranges| {
                                if stop() {
                                    return Err(stopped());
                                }
                                tile_digest(self, level, frame, channel, ranges)
                            })
                            .collect::<Result<Vec<_>, Error>>()
                    } else {
                        pool.install(|| {
                            tiles
                                .par_iter()
                                .map(|ranges| {
                                    if stop() {
                                        return Err(stopped());
                                    }
                                    tile_digest(self, level, frame, channel, ranges)
                                })
                                .collect::<Result<Vec<_>, Error>>()
                        })
                    };
                    let digests = match digests {
                        Ok(digests) => digests,
                        Err(_) if stop() => return Ok(None),
                        Err(error) => return Err(error),
                    };
                    for (ranges, digest) in tiles.iter().zip(digests) {
                        digest_ranges(&mut hasher, ranges);
                        hasher.update(digest);
                    }
                }
            }
        }
        if stop() {
            return Ok(None);
        }
        let fingerprint = Fingerprint::new(hasher.finalize().into());
        self.publish_identity(fingerprint);
        Ok(Some(fingerprint))
    }
}

fn stopped() -> Error {
    Error::Resolved {
        detail: "the fingerprint scan stopped".to_string(),
    }
}

fn tile_digest(
    image: &Image,
    level: usize,
    frame: u32,
    channel: usize,
    ranges: &[Range<u32>; 3],
) -> Result<[u8; 32], Error> {
    let mut hasher = Sha256::new();
    integer(
        &mut hasher,
        u64::from(image.pyramid().channels()[channel].format().code()),
    );
    integer(&mut hasher, channel as u64);
    integer(&mut hasher, u64::from(frame));
    integer(&mut hasher, level as u64);
    digest_ranges(&mut hasher, ranges);
    let data = image.read_region(frame, level, channel, ranges, &grana_warp::Warp::IDENTITY)?;
    let expected = ranges
        .iter()
        .map(|range| u64::from(range.end - range.start))
        .product::<u64>();
    assert_eq!(
        data.voxel_count() as u64,
        expected,
        "a read region holds the voxels its ranges name"
    );
    assert_eq!(
        data.format(),
        image.pyramid().channels()[channel].format(),
        "a read region carries the format of its channel"
    );
    data.for_each_le_bytes(&mut |bytes| hasher.update(bytes));
    Ok(hasher.finalize().into())
}

fn digest_ranges(hasher: &mut Sha256, ranges: &[Range<u32>; 3]) {
    for range in ranges {
        integer(hasher, u64::from(range.start));
        integer(hasher, u64::from(range.end));
    }
}

fn digest_pyramid(hasher: &mut Sha256, pyramid: &Pyramid) {
    integer(hasher, u64::from(pyramid.frame_count()));
    integer(hasher, u64::from(pyramid.frame_interval().to_bits()));
    integer(hasher, pyramid.stored() as u64);
    integer(hasher, u64::from(pyramid.calibration().index()));
    for level in pyramid.levels() {
        let extent = level.extent();
        for value in [extent.x(), extent.y(), extent.z()] {
            integer(hasher, u64::from(value));
        }
        let spacing = level.basis();
        for axis in 0..3 {
            for value in spacing.column(axis) {
                integer(hasher, u64::from(value.to_bits()));
            }
        }
        for value in level.origin() {
            integer(hasher, u64::from(value.to_bits()));
        }
    }
    for value in pyramid.placement() {
        integer(hasher, u64::from(value.to_bits()));
    }
    integer(hasher, pyramid.channels().len() as u64);
    for channel in pyramid.channels() {
        integer(hasher, u64::from(channel.format().code()));
        integer(hasher, u64::from(channel.semantics().code()));
        match channel.no_data() {
            Some(no_data) => {
                integer(hasher, 1);
                integer(hasher, u64::from(no_data.format().code()));
                integer(hasher, no_data.bits());
            }
            None => integer(hasher, 0),
        }
    }
}

fn integer(hasher: &mut Sha256, value: u64) {
    hasher.update(value.to_le_bytes());
}
