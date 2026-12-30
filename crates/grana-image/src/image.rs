use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use grana_core::{
    BRICK_SIDE, BrickCoord, BrickData, BrickGrid, ChannelInfo, Extent, NoData, Pyramid, VoxelData,
    pad_brick,
};
use grana_warp::{Warp, Warps};

use crate::Error;
use crate::align;
use crate::read::Read;
use crate::reader::{Format, Reader, Sampling};
use crate::slice::{PlaneReuse, Vault, default_root, mix, stamp};
use crate::{Series, Source};

const RESOLVED_LIMIT: usize = 8;

const FNV_BASE: u64 = 0xcbf2_9ce4_8422_2325;

pub struct Image {
    pyramid: Pyramid,
    series: Vec<Series>,
    selected: usize,
    warps: Vec<Warp>,
    identity: Arc<crate::identity::IdentityCell>,
    vault: Vault,
}

impl Image {
    pub fn open(source: &Source) -> Result<Self, Error> {
        Self::open_with_cache(source, default_root())
    }

    pub fn open_with_cache(source: &Source, cache: Option<PathBuf>) -> Result<Self, Error> {
        Self::open_inner(source, cache, true, Sampling::Measured)
    }

    pub fn open_channels(source: &Source, channels: &[String]) -> Result<Self, Error> {
        Self::open_inner(source, default_root(), true, Sampling::Channels(channels))
    }

    pub fn open_display(source: &Source) -> Result<Self, Error> {
        Self::open_inner(source, default_root(), true, Sampling::Visible)
    }

    pub fn open_stored_with_cache(source: &Source, cache: Option<PathBuf>) -> Result<Self, Error> {
        Self::open_inner(source, cache, false, Sampling::Measured)
    }

    pub fn open_metadata(source: &Source) -> Result<Self, Error> {
        Self::open_inner(source, default_root(), true, Sampling::Metadata)
    }

    fn open_inner(
        source: &Source,
        cache: Option<PathBuf>,
        registered: bool,
        sampling: Sampling<'_>,
    ) -> Result<Self, Error> {
        let (reader, series) = match source {
            Source::File {
                path,
                series,
                group,
                selection,
                time_pages,
                ..
            } => Reader::open_file(
                path,
                *series,
                group.as_deref(),
                selection,
                *time_pages,
                sampling,
            )?,
            Source::Remote {
                url,
                series,
                group,
                selection,
                ..
            } => Reader::open_remote(url, *series, group.as_deref(), selection, sampling)?,
        };
        let frames = reader.pyramid().frame_count();
        let warps = if registered {
            (0..frames).map(|time| reader.warp(time)).collect()
        } else {
            vec![Warp::IDENTITY; frames as usize]
        };
        let pyramid = match source.spacing() {
            Some(spacing) => reader
                .pyramid()
                .rescaled(spacing, grana_core::Calibration::Declared),
            None => reader.pyramid().clone(),
        };
        let pyramid = extended(&pyramid);
        let weak = identity(
            source,
            &geometry(&pyramid),
            reader.digest(),
            content_of(&pyramid),
        );
        let spares = weak.map_or_else(anonymous, |_| 0);
        let cell = Arc::new(crate::identity::IdentityCell::new(weak, spares));
        let vault = Vault::new(
            reader,
            cell.namespace(),
            weak.and(cache.as_deref()),
            &pyramid,
        )?;
        Ok(Self {
            pyramid,
            series,
            selected: source.series(),
            warps,
            identity: cell,
            vault,
        })
    }

    pub fn series(&self) -> &[Series] {
        &self.series
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn name(&self) -> &str {
        self.vault.reader().name()
    }

    pub fn resolved_name(&self) -> &str {
        self.series
            .get(self.selected)
            .and_then(Series::name)
            .unwrap_or_else(|| self.name())
    }

    pub fn transfer(&self) -> Option<Arc<grana_format::zarr::Transfer>> {
        self.vault.reader().transfer()
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn warp(&self) -> &Warp {
        &self.warps[0]
    }

    pub fn warp_at(&self, time: u32) -> &Warp {
        &self.warps[time as usize]
    }

    pub fn decode(&self) -> Option<grana_format::zarr::Decode> {
        self.vault.reader().decode()
    }

    pub fn labels(&self) -> Result<grana_format::zarr::Labels, Error> {
        self.vault.reader().labels()
    }

    pub fn tables(&self) -> Result<grana_format::zarr::Tables, Error> {
        self.vault.reader().tables()
    }

    pub fn elements(&self) -> Result<grana_format::zarr::Elements, Error> {
        self.vault.reader().elements()
    }

    pub fn is_spatial(&self) -> Result<bool, Error> {
        self.vault.reader().is_spatial()
    }

    pub fn spatial_system(&self) -> Option<&str> {
        self.vault.reader().spatial_system()
    }

    pub fn spatial_shapes(&self, name: &str) -> Result<grana_format::zarr::Shapes, Error> {
        self.vault.reader().spatial_shapes(name)
    }

    pub fn spatial_points(&self, name: &str) -> Result<Vec<[f64; 3]>, Error> {
        self.vault.reader().spatial_points(name)
    }

    pub fn format(&self) -> Option<Format> {
        self.vault.reader().format()
    }

    pub fn scene_info(&self) -> Option<grana_format::zarr::SceneInfo> {
        self.vault.reader().scene_info()
    }

    pub fn identity(&self) -> Option<u64> {
        self.identity.identity()
    }

    pub(crate) fn publish_identity(&self, fingerprint: grana_core::Fingerprint) {
        self.identity.publish(fingerprint);
    }

    pub fn stamp(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        self.vault
            .stamp_range(&self.pyramid, time, level, channel, z)
    }

    pub fn hollow(&self, level: usize, time: u32) -> Option<Vec<u64>> {
        assert!(
            level < self.pyramid.level_count(),
            "a hollow grid addresses a level inside the pyramid"
        );
        self.vault
            .load_hollow(&self.pyramid, level, time)
            .expect("a hollow grid loads for a level inside the pyramid")
    }

    pub fn save_hollow(&self, level: usize, time: u32, words: &[u64]) {
        assert!(
            level < self.pyramid.level_count(),
            "a hollow grid addresses a level inside the pyramid"
        );
        self.vault
            .save_hollow(&self.pyramid, level, time, words)
            .expect("a hollow grid saves for a level inside the pyramid");
    }

    pub fn plane_reuse(&self) -> PlaneReuse {
        self.vault.reuse()
    }

    pub fn family(&self) -> Option<grana_format::readout::Family> {
        self.vault.reader().family()
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warp: &Warp,
    ) -> Result<VoxelData, Error> {
        self.level_extent(level)?;
        self.window(time, level, channel, ranges, warp)
    }

    pub fn fill(&self, channel: usize) -> Result<NoData, Error> {
        self.pyramid
            .channels()
            .get(channel)
            .map(ChannelInfo::fill)
            .ok_or_else(|| Error::Resolved {
                detail: "the requested channel does not exist".to_string(),
            })
    }

    pub fn read_brick(
        &self,
        time: u32,
        level: usize,
        coord: BrickCoord,
        warps: &Warps,
    ) -> Result<BrickData, Error> {
        let extent = self.level_extent(level)?;
        let grid = BrickGrid::new(extent);
        let counts = grid.counts();
        if coord.x() >= counts[0] || coord.y() >= counts[1] || coord.z() >= counts[2] {
            return Err(Error::Resolved {
                detail: "the brick lies outside the level".to_string(),
            });
        }
        if let Some(fill) = self.empty(time, level, coord, warps)? {
            return Ok(BrickData::new(
                (0..self.pyramid.channel_count())
                    .map(|_| grana_core::blank_brick(fill))
                    .collect(),
            ));
        }
        let bricks = (0..self.pyramid.channel_count())
            .map(|channel| self.brick(time, level, channel, coord, warps.get(channel)))
            .collect::<Result<Vec<_>, Error>>()?;
        Ok(BrickData::new(bricks))
    }

    pub fn empty(
        &self,
        time: u32,
        level: usize,
        coord: BrickCoord,
        warps: &Warps,
    ) -> Result<Option<NoData>, Error> {
        if level >= self.pyramid.level_count()
            || !warps.identity()
            || !self.warps.get(time as usize).is_some_and(Warp::identity)
        {
            return Ok(None);
        }
        let fill = if let Some(mask) = self.vault.mask(level) {
            let index = BrickGrid::new(self.pyramid.level(level).extent()).index(coord);
            if mask[index / 64] & (1 << (index % 64)) == 0 {
                return Ok(None);
            }
            self.pyramid.channels()[0].fill()
        } else if level < self.pyramid.stored()
            && let Some(fill) = self.vault.reader().empty(time, level, coord)?
        {
            fill
        } else {
            return Ok(None);
        };
        let uniform = self
            .pyramid
            .channels()
            .iter()
            .all(|channel| channel.format() == fill.format());
        Ok(uniform.then_some(fill))
    }

    fn brick(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        coord: BrickCoord,
        warp: &Warp,
    ) -> Result<VoxelData, Error> {
        let extent = self.level_extent(level)?;
        let grid = BrickGrid::new(extent);
        let spatial = grid.padded_range(coord);
        let origin = [spatial[0].start, spatial[1].start, spatial[2].start];
        let covered = covered_extent(&spatial);
        let data = self.window(time, level, channel, &spatial, warp)?;
        Ok(pad_brick(
            &data,
            origin,
            covered,
            grid.origin(coord),
            extent,
        ))
    }

    fn window(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warp: &Warp,
    ) -> Result<VoxelData, Error> {
        let fill = self.fill(channel)?;
        let warp = match self.warps.get(time as usize) {
            Some(base) => warp.added(base),
            None => {
                return Err(Error::Resolved {
                    detail: "the requested frame does not exist".to_string(),
                });
            }
        };
        if warp.identity() {
            return self
                .vault
                .window(&self.pyramid, Read::new(time, level, channel, ranges, fill));
        }
        self.aligned(Read::new(time, level, channel, ranges, fill), &warp)
    }

    fn aligned(&self, read: Read<'_>, warp: &Warp) -> Result<VoxelData, Error> {
        let Read {
            level,
            channel,
            ranges,
            fill,
            ..
        } = read;
        let extent = self.level_extent(level)?;
        let info = self.pyramid.level(level);
        let semantics = self.pyramid.channels()[channel].semantics();
        let limits = [extent.x(), extent.y(), extent.z()];
        let plan = align::plan(ranges, info, warp, limits);
        if plan.source().iter().any(|range| range.start >= range.end) {
            return Ok(align::filled(fill, ranges));
        }
        let data = self.vault.window(&self.pyramid, read.at(plan.source()))?;
        Ok(align::resample(&data, &plan, ranges, semantics, fill))
    }

    fn level_extent(&self, level: usize) -> Result<Extent, Error> {
        if level >= self.pyramid.level_count() {
            return Err(Error::Resolved {
                detail: "the requested resolution level does not exist".to_string(),
            });
        }
        Ok(self.pyramid.level(level).extent())
    }
}

fn extended(pyramid: &Pyramid) -> Pyramid {
    let mut levels = pyramid.levels().to_vec();
    let stored = levels.len();
    while levels.len() - stored < RESOLVED_LIMIT {
        let last = *levels.last().expect("a source holds at least one level");
        if last.extent().max_dimension() <= BRICK_SIDE {
            break;
        }
        levels.push(last.coarser());
    }
    Pyramid::placed(
        levels,
        stored,
        pyramid.channels().to_vec(),
        pyramid.frame_count(),
        pyramid.frame_interval(),
        pyramid.placement(),
        pyramid.calibration(),
    )
    .with_orientations(pyramid.orientations())
}

fn covered_extent(ranges: &[Range<u32>; 3]) -> Extent {
    Extent::new(
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    )
}

fn geometry(pyramid: &Pyramid) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&stamp(FNV_BASE).to_le_bytes());
    bytes.extend_from_slice(&(pyramid.stored() as u64).to_le_bytes());
    bytes.extend_from_slice(&(pyramid.frame_count() as u64).to_le_bytes());
    for level in pyramid.levels() {
        let extent = level.extent();
        for value in [extent.x(), extent.y(), extent.z()] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let basis = level.basis();
        for axis in 0..3 {
            for value in basis.column(axis) {
                bytes.extend_from_slice(&value.to_bits().to_le_bytes());
            }
        }
        for value in level.origin() {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
    }
    for value in pyramid.placement() {
        bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }
    for channel in pyramid.channels() {
        bytes.extend_from_slice(channel.name().as_bytes());
        bytes.push(channel.format().code());
        bytes.push(channel.semantics().code());
    }
    bytes
}

fn content_of(pyramid: &Pyramid) -> u64 {
    let mut hash = mix(FNV_BASE, b"grana-content");
    for channel in pyramid.channels() {
        match channel.histogram() {
            Some(histogram) => {
                hash = mix(hash, &[1]);
                hash = mix(hash, &histogram.digest().to_le_bytes());
            }
            None => hash = mix(hash, &[0]),
        }
        let intensity = channel.intensity();
        hash = mix(hash, &intensity.min().to_bits().to_le_bytes());
        hash = mix(hash, &intensity.max().to_bits().to_le_bytes());
    }
    hash
}

fn identity(source: &Source, geometry: &[u8], dataset: Option<u64>, content: u64) -> Option<u64> {
    let mut hash = mix(FNV_BASE, geometry);
    match source {
        Source::File {
            path,
            series,
            group,
            selection,
            ..
        } => {
            let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            hash = mix(hash, resolved.to_string_lossy().as_bytes());
            hash = mix(hash, &(*series as u64).to_le_bytes());
            if let Some(group) = group {
                hash = mix(hash, group.as_bytes());
            }
            for path in selection.paths() {
                hash = mix(hash, path.as_bytes());
            }
            match dataset {
                Some(digest) => Some(mix(
                    mix(hash, &digest.to_le_bytes()),
                    &content.to_le_bytes(),
                )),
                None => {
                    let metadata = std::fs::metadata(path).ok()?;
                    if metadata.is_dir() {
                        return None;
                    }
                    Some(mix(
                        mix(hash, &grana_file::identity(path, &metadata).to_le_bytes()),
                        &content.to_le_bytes(),
                    ))
                }
            }
        }
        Source::Remote {
            url,
            series,
            group,
            selection,
            ..
        } => {
            let mut hash = mix(hash, url.as_bytes());
            hash = mix(hash, &(*series as u64).to_le_bytes());
            if let Some(group) = group {
                hash = mix(hash, group.as_bytes());
            }
            for path in selection.paths() {
                hash = mix(hash, path.as_bytes());
            }
            hash = mix(hash, &anonymous().to_le_bytes());
            Some(mix(
                mix(hash, &dataset?.to_le_bytes()),
                &content.to_le_bytes(),
            ))
        }
    }
}

fn anonymous() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static ORDINAL: AtomicU64 = AtomicU64::new(0);
    let ordinal = ORDINAL.fetch_add(1, Ordering::Relaxed);
    mix(mix(FNV_BASE, b"grana-anonymous"), &ordinal.to_le_bytes())
}
