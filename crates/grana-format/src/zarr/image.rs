use grana_sync::Cancel;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use grana_volume::{
    Calibration, Census, ChannelInfo, Intensity, Measured, NoData, Pyramid, Statistics, VoxelData,
    VoxelFormat, VoxelSemantics, name_of, tint_of,
};
use serde_json::{Map, Value};
use zarrs::array::chunk_grid::api::ChunkShapeTraits;
use zarrs::array::data_type::{
    bfloat16, bool, float16, float32, float64, int8, int16, int32, int64, uint8, uint16, uint32,
    uint64,
};
use zarrs::array::{Array, ArrayShardedExt, ArraySubset};
use zarrs::group::Group;
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;
use crate::zarr::axes::{self, Layout};
use crate::zarr::metadata::{self, ChannelMetadata};
use crate::zarr::outline::Outline;
use crate::zarr::root::Root;
use crate::zarr::scene::Scene;
use crate::zarr::tile::{Counters, Decode, Store};

struct LevelArray {
    path: String,
    array: Arc<Array<dyn ReadableStorageTraits>>,
    layout: Layout,
    unit: [u32; 3],
    no_data: NoData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Footprint {
    Display,
    Source,
}

pub struct Image {
    kind: Kind,
}

enum Kind {
    Group(Box<GroupImage>),
    Scene(Box<Scene>),
}

pub struct GroupImage {
    root: Root,
    group: String,
    name: String,
    version: String,
    minor: u32,
    levels: Vec<LevelArray>,
    pyramid: Pyramid,
    axes: Vec<metadata::Axis>,
    datasets: Vec<metadata::Dataset>,
    systems: Vec<metadata::System>,
    intrinsic: Option<String>,
    counters: Counters,
    identity: Option<u64>,
}

impl Image {
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_root(Root::local(path)?, "/")
    }

    pub fn open_group(path: &Path, group: &str) -> Result<Self, Error> {
        Self::open_root(Root::local(path)?, group)
    }

    pub fn outline(root: &Root, group: &str) -> Result<Outline, Error> {
        GroupImage::outline(root, group)
    }

    pub fn open_root(root: Root, group: &str) -> Result<Self, Error> {
        let attributes = crate::zarr::hcs::attributes(&root, group)?;
        let fields = crate::zarr::hcs::fields(&attributes);
        if fields.contains_key("multiscales") {
            let image = GroupImage::open(&root, group, attributes, Footprint::Display)?;
            return Ok(Self {
                kind: Kind::Group(Box::new(image)),
            });
        }
        if fields.contains_key("scene") {
            let scene = Scene::open(root, group, &attributes)?;
            return Ok(Self {
                kind: Kind::Scene(Box::new(scene)),
            });
        }
        Err(metadata::absent(&root.tag(group), &attributes, fields))
    }

    pub fn decode(&self) -> Decode {
        match &self.kind {
            Kind::Group(image) => image.decode(),
            Kind::Scene(scene) => scene.decode(),
        }
    }

    pub fn empty(
        &self,
        time: u32,
        level: usize,
        coord: grana_volume::BrickCoord,
    ) -> Result<Option<NoData>, Error> {
        match &self.kind {
            Kind::Group(image) => image.empty(time, level, coord),
            Kind::Scene(_) => Ok(None),
        }
    }

    pub fn name(&self) -> &str {
        match &self.kind {
            Kind::Group(image) => image.name(),
            Kind::Scene(scene) => scene.name(),
        }
    }

    pub fn transfer(&self) -> Option<Arc<grana_net::Transfer>> {
        match &self.kind {
            Kind::Group(image) => image.transfer(),
            Kind::Scene(scene) => scene.transfer(),
        }
    }

    pub fn identity(&self) -> Option<u64> {
        match &self.kind {
            Kind::Group(image) => image.identity(),
            Kind::Scene(scene) => scene.identity(),
        }
    }

    pub fn stamps(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        match &self.kind {
            Kind::Group(image) => image.stamps(level, time, channel, x, y, z),
            Kind::Scene(scene) => scene.stamps(level, time, channel, x, y, z),
        }
    }

    pub fn labels(&self) -> Result<crate::zarr::Labels, Error> {
        match &self.kind {
            Kind::Group(image) => image.labels(),
            Kind::Scene(_) => Ok(crate::zarr::Labels::empty()),
        }
    }

    pub fn pyramid(&self) -> &Pyramid {
        match &self.kind {
            Kind::Group(image) => image.pyramid(),
            Kind::Scene(scene) => scene.pyramid(),
        }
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
        match &self.kind {
            Kind::Group(image) => image.read_region(time, level, channel, x, y, z),
            Kind::Scene(scene) => scene.read_region(time, level, channel, x, y, z),
        }
    }
}

impl GroupImage {
    pub fn open_group(path: &Path, group: &str) -> Result<Self, Error> {
        let root = Root::local(path)?;
        let attributes = crate::zarr::hcs::attributes(&root, group)?;
        Self::open(&root, group, attributes, Footprint::Display)
    }

    pub(crate) fn open_member(root: &Root, group: &str) -> Result<Self, Error> {
        let attributes = crate::zarr::hcs::attributes(root, group)?;
        Self::open(root, group, attributes, Footprint::Source)
    }

    pub(crate) fn open(
        root: &Root,
        group: &str,
        attributes: Map<String, Value>,
        footprint: Footprint,
    ) -> Result<Self, Error> {
        let tag = root.tag(group);
        let metadata = metadata::parse(&tag, &attributes)?;
        let datasets = match footprint {
            Footprint::Display => &metadata.datasets,
            Footprint::Source => &metadata.source.datasets,
        };
        let readable: Arc<dyn ReadableStorageTraits> = root.readable();
        let mut levels = Vec::with_capacity(datasets.len());
        let mut channel_count = None;
        let mut frames = None;
        let mut interval = None;
        let mut format = None;
        let mut no_data = None;
        for dataset in datasets {
            let array_path = crate::zarr::hcs::join(group, &dataset.path);
            let array = Arc::new(open_array(readable.clone(), &array_path)?);
            let level_format = supported_format(&tag, &array)?;
            match format {
                None => format = Some(level_format),
                Some(known) if known != level_format => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the voxel data type".to_string(),
                    });
                }
                Some(_) => {}
            }
            let level_no_data = declared_no_data(&array_path, &array, level_format)?;
            match no_data {
                None => no_data = Some(level_no_data),
                Some(known) if known != level_no_data => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the fill value".to_string(),
                    });
                }
                Some(_) => {}
            }
            let layout =
                axes::layout(&metadata.axes, array.shape(), dataset).map_err(|detail| {
                    Error::Unsupported {
                        path: tag.clone(),
                        detail,
                    }
                })?;
            let count = u32::try_from(layout.channel_count()).map_err(|_| Error::Unsupported {
                path: tag.clone(),
                detail: "the channel axis is too long".to_string(),
            })?;
            match channel_count {
                None => channel_count = Some(count),
                Some(known) if known != count => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the channel count".to_string(),
                    });
                }
                Some(_) => {}
            }
            match frames {
                None => frames = Some(layout.frame_count()),
                Some(known) if known != layout.frame_count() => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the frame count".to_string(),
                    });
                }
                Some(_) => {}
            }
            match interval {
                None => interval = Some(layout.frame_interval()),
                Some(known) if known != layout.frame_interval() => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the frame interval".to_string(),
                    });
                }
                Some(_) => {}
            }
            levels.push(LevelArray {
                path: array_path.clone(),
                unit: unit_shape(&array_path, &array, &layout)?,
                array,
                layout,
                no_data: level_no_data,
            });
        }
        assert!(
            !levels.is_empty(),
            "a multiscale image has at least one dataset"
        );
        let frames = frames.expect("a multiscale image has at least one dataset");
        let interval = interval.expect("a multiscale image has at least one dataset");
        if !levels_ordered(&levels) {
            return Err(Error::Unsupported {
                path: tag,
                detail: "the multiscale levels are not ordered from fine to coarse".to_string(),
            });
        }
        let format = format.expect("a multiscale image has at least one dataset");
        let no_data = no_data.expect("a multiscale image has at least one dataset");
        let semantics = if metadata.label_image {
            VoxelSemantics::Label
        } else {
            VoxelSemantics::Scalar
        };
        let origin = root.tag(group);
        let digest = dataset_digest(root, &levels)?;
        let identity = digest.map(|digest| crate::zarr::identity::fold(&origin, digest));
        let counters = Counters::new();
        let channels = channels(
            Store {
                counters: &counters,
                identity,
            },
            &origin,
            &metadata.channels,
            format,
            no_data,
            &levels,
            semantics,
        )?;
        let name = metadata
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.name_at(group));
        let (level_metadata, placement) = crate::zarr::frame::levels(
            &levels
                .iter()
                .map(|level| level.layout.clone())
                .collect::<Vec<_>>(),
        )
        .map_err(|detail| Error::Unsupported {
            path: root.tag(group),
            detail,
        })?;
        let stored = level_metadata.len();
        let calibration = metadata.calibration.unwrap_or_else(|| {
            if datasets.iter().all(|dataset| dataset.placed) {
                Calibration::Recorded
            } else {
                Calibration::Uncalibrated
            }
        });
        Ok(Self {
            root: root.clone(),
            group: group.to_string(),
            name,
            version: metadata.version,
            minor: metadata.minor,
            levels,
            pyramid: Pyramid::placed(
                level_metadata,
                stored,
                channels,
                frames,
                interval,
                placement,
                calibration,
            ),
            axes: metadata.axes,
            datasets: datasets.clone(),
            systems: metadata.systems,
            intrinsic: metadata.source.name,
            counters,
            identity,
        })
    }

    pub(crate) fn decode(&self) -> Decode {
        self.counters.stats()
    }

    fn outline(root: &Root, group: &str) -> Result<Outline, Error> {
        let tag = root.tag(group);
        let opened = Group::open(root.listable(), group).map_err(|error| Error::Open {
            path: tag.clone(),
            detail: error.to_string(),
        })?;
        let metadata = metadata::parse(&tag, opened.attributes())?;
        let dataset = metadata
            .datasets
            .first()
            .expect("a multiscale image lists a dataset");
        let array_path = crate::zarr::hcs::join(group, &dataset.path);
        let array = open_array(root.readable(), &array_path)?;
        let layout = axes::layout(&metadata.axes, array.shape(), dataset)
            .map_err(|detail| Error::Unsupported { path: tag, detail })?;
        let channels = u32::try_from(layout.channel_count()).map_err(|_| Error::Unsupported {
            path: array_path,
            detail: "the channel axis is too long".to_string(),
        })?;
        Ok(Outline::new(layout.extent, channels, layout.frame_count()))
    }

    pub(crate) fn version(&self) -> &str {
        &self.version
    }

    pub(crate) fn minor(&self) -> u32 {
        self.minor
    }

    pub(crate) fn axes(&self) -> &[metadata::Axis] {
        &self.axes
    }

    pub(crate) fn datasets(&self) -> &[metadata::Dataset] {
        &self.datasets
    }

    pub(crate) fn systems(&self) -> &[metadata::System] {
        &self.systems
    }

    pub(crate) fn intrinsic(&self) -> Option<&str> {
        self.intrinsic.as_deref()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn transfer(&self) -> Option<Arc<grana_net::Transfer>> {
        self.root.transfer()
    }

    pub fn identity(&self) -> Option<u64> {
        self.identity
    }

    pub fn stamps(
        &self,
        level: usize,
        time: u32,
        channel: usize,
        x: Range<u32>,
        y: Range<u32>,
        z: Range<u32>,
    ) -> Result<Option<u64>, Error> {
        let Some(level) = self.levels.get(level) else {
            return Err(Error::Region {
                array: self.root.tag(&self.group),
                detail: "the requested resolution level does not exist".to_string(),
            });
        };
        if time >= self.pyramid.frame_count() {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: "the requested frame does not exist".to_string(),
            });
        }
        if channel >= self.pyramid.channel_count() {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: format!(
                    "the channel {channel} lies outside the {} available channels",
                    self.pyramid.channel_count()
                ),
            });
        }
        let ranges = level
            .layout
            .ranges(u64::from(time), channel as u64, x, y, z);
        let subset = ArraySubset::new_with_ranges(&ranges);
        let array = &level.array;
        let Some(chunks) = array
            .chunks_in_array_subset(&subset)
            .map_err(|error| Error::Read {
                array: level.path.clone(),
                detail: error.to_string(),
            })?
        else {
            return Ok(None);
        };
        let keys = chunk_keys(array, chunks.start(), chunks.shape());
        self.root.witness(&level.path).stamp(keys.into_iter())
    }

    pub fn labels(&self) -> Result<crate::zarr::Labels, Error> {
        let layouts = self
            .levels
            .iter()
            .map(|level| level.layout.clone())
            .collect::<Vec<_>>();
        let frame = crate::zarr::frame::Frame::new(self.pyramid.placement(), &layouts);
        crate::zarr::label::read_at(&self.root, &self.group, &frame)
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    fn empty(
        &self,
        time: u32,
        level: usize,
        coord: grana_volume::BrickCoord,
    ) -> Result<Option<NoData>, Error> {
        if self.root.path().is_none() {
            return Ok(None);
        }
        let Some(held) = self.levels.get(level) else {
            return Ok(None);
        };
        if time >= held.layout.frame_count() {
            return Ok(None);
        }
        let grid = grana_volume::BrickGrid::new(held.layout.extent);
        let counts = grid.counts();
        if coord.x() >= counts[0] || coord.y() >= counts[1] || coord.z() >= counts[2] {
            return Ok(None);
        }
        let ranges = grid.padded_range(coord);
        let storage = held.array.storage();
        for channel in 0..held.layout.channel_count() {
            let subset = ArraySubset::new_with_ranges(&held.layout.ranges(
                u64::from(time),
                channel,
                ranges[0].clone(),
                ranges[1].clone(),
                ranges[2].clone(),
            ));
            let Some(chunks) = held
                .array
                .chunks_in_array_subset(&subset)
                .map_err(|error| Error::Read {
                    array: held.path.clone(),
                    detail: error.to_string(),
                })?
            else {
                return Ok(None);
            };
            for indices in chunks.indices() {
                let present =
                    storage
                        .size_key(&held.array.chunk_key(&indices))
                        .map_err(|error| Error::Read {
                            array: held.path.clone(),
                            detail: error.to_string(),
                        })?;
                if present.is_some() {
                    return Ok(None);
                }
            }
        }
        Ok(Some(held.no_data))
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
        let index = level;
        let Some(level) = self.levels.get(index) else {
            return Err(Error::Region {
                array: self.root.tag(&self.group),
                detail: "the requested resolution level does not exist".to_string(),
            });
        };
        if time >= self.pyramid.frame_count() {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: "the requested frame does not exist".to_string(),
            });
        }
        if channel >= self.pyramid.channel_count() {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: format!(
                    "the channel {channel} lies outside the {} available channels",
                    self.pyramid.channel_count()
                ),
            });
        }
        let extent = level.layout.extent;
        if x.start >= x.end
            || x.end > extent.x()
            || y.start >= y.end
            || y.end > extent.y()
            || z.start >= z.end
            || z.end > extent.z()
        {
            return Err(Error::Region {
                array: level.path.clone(),
                detail: "the region lies outside the array extent".to_string(),
            });
        }
        let ranges = [x.clone(), y.clone(), z.clone()];
        let unit = crate::zarr::tile::Unit {
            identity: self.identity,
            level: index,
            array: &level.array,
            layout: &level.layout,
            path: &level.path,
            shape: level.unit,
            no_data: level.no_data,
        };
        let data = crate::zarr::tile::read(&unit, time, channel as u32, &ranges, &self.counters)?;
        let expected =
            u64::from(x.end - x.start) * u64::from(y.end - y.start) * u64::from(z.end - z.start);
        if data.voxel_count() as u64 != expected {
            return Err(Error::Read {
                array: level.path.clone(),
                detail: "the decoded region has an unexpected voxel count".to_string(),
            });
        }
        Ok(data)
    }
}

pub fn outlines(root: &Root, groups: &[&str]) -> Result<Vec<Outline>, Error> {
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let workers = crate::zarr::parallel::threads().min(groups.len());
    let next = AtomicUsize::new(0);
    let stopped = Cancel::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| -> Result<Vec<(usize, Outline)>, Error> {
                let mut resolved = Vec::new();
                while !stopped.cancelled() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= groups.len() {
                        break;
                    }
                    match Image::outline(root, groups[index]) {
                        Ok(outline) => resolved.push((index, outline)),
                        Err(error) => {
                            stopped.trigger();
                            return Err(error);
                        }
                    }
                }
                Ok(resolved)
            }));
        }
        let mut failure = None;
        let mut resolved = Vec::with_capacity(groups.len());
        for handle in handles {
            match handle.join() {
                Ok(Ok(local)) => resolved.extend(local),
                Ok(Err(error)) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                }
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        resolved.sort_by_key(|(index, _)| *index);
        Ok(resolved.into_iter().map(|(_, outline)| outline).collect())
    })
}

fn chunk_keys(
    array: &Array<dyn ReadableStorageTraits>,
    start: &[u64],
    shape: &[u64],
) -> Vec<String> {
    if shape.contains(&0) {
        return Vec::new();
    }
    let mut keys = Vec::new();
    let mut cursor = vec![0u64; start.len()];
    loop {
        let indices = start
            .iter()
            .zip(&cursor)
            .map(|(start, step)| start + step)
            .collect::<Vec<_>>();
        keys.push(array.chunk_key(&indices).as_str().to_string());
        let mut carried = true;
        for axis in (0..cursor.len()).rev() {
            cursor[axis] += 1;
            if cursor[axis] < shape[axis] {
                carried = false;
                break;
            }
            cursor[axis] = 0;
        }
        if carried {
            return keys;
        }
    }
}

fn levels_ordered(levels: &[LevelArray]) -> bool {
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

const MANIFEST_LIMIT: u64 = 1 << 14;

fn dataset_digest(root: &Root, levels: &[LevelArray]) -> Result<Option<u64>, Error> {
    let metadata = levels
        .iter()
        .map(|level| {
            let array = serde_json::to_vec(level.array.metadata())
                .expect("the array metadata of a level serializes to json");
            (level.path.clone(), array)
        })
        .collect::<Vec<_>>();
    let Some(mut hash) = crate::zarr::identity::dataset(root.path(), &metadata) else {
        return Err(Error::Metadata {
            path: root.display(),
            detail: "the dataset directory does not expose its timestamps".to_string(),
        });
    };
    if let Some(path) = root.path() {
        let names = levels
            .iter()
            .map(|level| level.path.clone())
            .collect::<Vec<_>>();
        let (manifest, entries) =
            crate::zarr::identity::manifest(path, &names).map_err(|error| Error::Open {
                path: root.display(),
                detail: format!("the dataset chunks cannot be inventoried: {error}"),
            })?;
        hash = crate::zarr::witness::mix(hash, &manifest.to_le_bytes());
        hash = crate::zarr::witness::mix(hash, &entries.to_le_bytes());
        return Ok(Some(hash));
    }
    let mut budget = MANIFEST_LIMIT;
    for level in levels {
        let keys = sample_keys(&level.array, budget);
        budget = budget.saturating_sub(keys.len() as u64);
        let Some(stamp) = root.witness(&level.path).stamp(keys.into_iter())? else {
            return Ok(None);
        };
        hash = crate::zarr::witness::mix(hash, &stamp.to_le_bytes());
    }
    Ok(Some(hash))
}

fn sample_keys(array: &Array<dyn ReadableStorageTraits>, budget: u64) -> Vec<String> {
    let shape = array.shape();
    if shape.contains(&0) || budget == 0 {
        return Vec::new();
    }
    let ranges = shape.iter().map(|extent| 0..*extent).collect::<Vec<_>>();
    let subset = ArraySubset::new_with_ranges(&ranges);
    let Some(chunks) = array.chunks_in_array_subset(&subset).ok().flatten() else {
        return Vec::new();
    };
    let start = chunks.start();
    let grid = chunks.shape();
    let total = grid
        .iter()
        .fold(1u64, |held, extent| held.saturating_mul(*extent));
    if total == 0 {
        return Vec::new();
    }
    let stride = total.div_ceil(budget).max(1);
    let mut keys = Vec::new();
    let mut index = 0u64;
    loop {
        let mut remaining = index;
        let mut indices = vec![0u64; grid.len()];
        for axis in (0..grid.len()).rev() {
            indices[axis] = start[axis] + remaining % grid[axis];
            remaining /= grid[axis];
        }
        keys.push(array.chunk_key(&indices).as_str().to_string());
        let Some(next) = index.checked_add(stride) else {
            break;
        };
        if next >= total {
            break;
        }
        index = next;
    }
    keys
}

fn open_array(
    store: Arc<dyn ReadableStorageTraits>,
    path: &str,
) -> Result<Array<dyn ReadableStorageTraits>, Error> {
    Array::open(store, path).map_err(|error| Error::Open {
        path: path.to_string(),
        detail: error.to_string(),
    })
}

pub(crate) fn supported_format(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
) -> Result<VoxelFormat, Error> {
    let data_type = array.data_type();
    let formats = [
        (uint8(), VoxelFormat::U8),
        (uint16(), VoxelFormat::U16),
        (uint32(), VoxelFormat::U32),
        (uint64(), VoxelFormat::U64),
        (int8(), VoxelFormat::I8),
        (int16(), VoxelFormat::I16),
        (int32(), VoxelFormat::I32),
        (int64(), VoxelFormat::I64),
        (float32(), VoxelFormat::F32),
        (float64(), VoxelFormat::F64),
        (float16(), VoxelFormat::F32),
        (bfloat16(), VoxelFormat::F32),
        (bool(), VoxelFormat::U8),
    ];
    formats
        .into_iter()
        .find_map(|(held, format)| (data_type == &held).then_some(format))
        .ok_or_else(|| Error::Unsupported {
            path: path.to_string(),
            detail: format!("the voxel data type `{data_type}` is not supported"),
        })
}

fn unit_shape(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
    layout: &Layout,
) -> Result<[u32; 3], Error> {
    let shape = if array.is_sharded() {
        array
            .effective_subchunk_shape()
            .map(|shape| shape.to_array_shape())
    } else {
        let indices = vec![0u64; array.chunk_grid_shape().len()];
        array
            .chunk_shape(&indices)
            .ok()
            .map(|shape| shape.to_array_shape())
    };
    let shape = shape.ok_or_else(|| Error::Metadata {
        path: path.to_string(),
        detail: "the array chunk grid declares no regular chunk shape".to_string(),
    })?;
    if shape.contains(&0) {
        return Err(Error::Metadata {
            path: path.to_string(),
            detail: "the array chunk shape holds an empty side".to_string(),
        });
    }
    Ok(layout.spatial(&shape))
}

pub(crate) fn retrieve(
    array: &Array<dyn ReadableStorageTraits>,
    subset: &ArraySubset,
    path: &str,
) -> Result<VoxelData, Error> {
    let mut read = |error: zarrs::array::ArrayError| Error::Read {
        array: path.to_string(),
        detail: error.to_string(),
    };
    let data_type = array.data_type();
    macro_rules! held {
        ($variant:ident, $type:ty) => {
            Ok(VoxelData::$variant(
                array
                    .retrieve_array_subset::<Vec<$type>>(subset)
                    .map_err(&mut read)?,
            ))
        };
    }
    if data_type == &uint8() {
        held!(U8, u8)
    } else if data_type == &uint16() {
        held!(U16, u16)
    } else if data_type == &uint32() {
        held!(U32, u32)
    } else if data_type == &uint64() {
        held!(U64, u64)
    } else if data_type == &int8() {
        held!(I8, i8)
    } else if data_type == &int16() {
        held!(I16, i16)
    } else if data_type == &int32() {
        held!(I32, i32)
    } else if data_type == &int64() {
        held!(I64, i64)
    } else if data_type == &float64() {
        held!(F64, f64)
    } else if data_type == &float32() {
        held!(F32, f32)
    } else if data_type == &float16() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<half::f16>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(half::f16::to_f32)
                .collect(),
        ))
    } else if data_type == &bfloat16() {
        Ok(VoxelData::F32(
            array
                .retrieve_array_subset::<Vec<half::bf16>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(half::bf16::to_f32)
                .collect(),
        ))
    } else if data_type == &bool() {
        Ok(VoxelData::U8(
            array
                .retrieve_array_subset::<Vec<bool>>(subset)
                .map_err(&mut read)?
                .into_iter()
                .map(u8::from)
                .collect(),
        ))
    } else {
        Err(Error::Unsupported {
            path: path.to_string(),
            detail: format!("the voxel data type `{data_type}` is not supported"),
        })
    }
}

fn channels(
    store: Store<'_>,
    origin: &str,
    metadata: &[ChannelMetadata],
    format: VoxelFormat,
    no_data: NoData,
    levels: &[LevelArray],
    semantics: VoxelSemantics,
) -> Result<Vec<ChannelInfo>, Error> {
    let count = levels
        .first()
        .map(|level| level.layout.channel_count())
        .and_then(|count| u32::try_from(count).ok())
        .expect("a multiscale image holds one to 4G channels");
    let frames = levels
        .first()
        .map(|level| level.layout.frame_count())
        .expect("a multiscale image holds at least one level");
    if !metadata.is_empty() && metadata.len() != count as usize {
        return Err(Error::Metadata {
            path: origin.to_string(),
            detail: format!(
                "the omero metadata describes {} channels but the image has {count}",
                metadata.len()
            ),
        });
    }
    (0..count)
        .map(|index| {
            let metadata = metadata.get(index as usize);
            let prior = metadata.map(|metadata| metadata.prior).unwrap_or_default();
            let name = metadata
                .and_then(|metadata| metadata.label.clone())
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| name_of(index));
            let tint = metadata
                .map(|metadata| metadata.tint)
                .unwrap_or_else(|| tint_of(index));
            let appearance = metadata.and_then(|metadata| metadata.appearance.clone());
            if let Some(color_table) = metadata.and_then(|metadata| metadata.color_table.clone()) {
                let info = ChannelInfo::declared(name, tint, color_table.indices(), format)
                    .with_color_table(color_table)
                    .with_no_data(no_data)
                    .with_illumination(prior.illumination);
                return Ok(match appearance {
                    Some(appearance) => info.with_appearance(appearance),
                    None => info,
                });
            }
            let data_range = metadata.and_then(|metadata| metadata.data).and_then(valid);
            let omero_window = metadata
                .and_then(|metadata| metadata.window)
                .and_then(valid);
            let sampled = sample_range(store, levels, index as usize, frames, no_data)?
                .ok_or_else(|| Error::Metadata {
                    path: origin.to_string(),
                    detail: format!("the channel {index} exposes no voxel to census"),
                })?;
            let statistics = match data_range {
                Some(data_range) => {
                    let noise = sampled.noise_at(data_range.span());
                    Statistics::declared(data_range, semantics).with_noise(noise)
                }
                None => match (sampled.labels(), semantics) {
                    (Some(labels), VoxelSemantics::Scalar) => Statistics::labelled(labels),
                    _ => Statistics::declared(sampled.statistics().intensity(), semantics)
                        .with_noise(sampled.statistics().noise()),
                },
            };
            let statistics = match prior.background {
                Some(background) => statistics.with_background(background),
                None => statistics,
            };
            let info = ChannelInfo::new(name, tint, statistics, format);
            let info = info.with_no_data(no_data);
            let info = info.with_illumination(prior.illumination);
            let info = match appearance {
                Some(appearance) => info.with_appearance(appearance),
                None => info,
            };
            let info = info.with_measured(sampled);
            Ok(match (omero_window, data_range) {
                (Some(window), _) => info.with_window(window),
                (None, Some(range)) => info.with_window(range),
                (None, None) => info,
            })
        })
        .collect()
}

fn sample_range(
    store: Store<'_>,
    levels: &[LevelArray],
    channel: usize,
    frames: u32,
    no_data: NoData,
) -> Result<Option<Measured>, Error> {
    let index = levels.len() - 1;
    let level = levels.last().expect("a multiscale image has a level");
    let unit = crate::zarr::tile::Unit {
        identity: store.identity,
        level: index,
        array: &level.array,
        layout: &level.layout,
        path: &level.path,
        shape: level.unit,
        no_data: level.no_data,
    };
    let mut census = Census::of(level.layout.extent, frames);
    let measured = census.measure(no_data.declared(), |time, ranges| {
        crate::zarr::tile::read(&unit, time, channel as u32, &ranges, store.counters)
    })?;
    Ok(Some(measured))
}

fn declared_no_data(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
    format: VoxelFormat,
) -> Result<NoData, Error> {
    let fill = array.fill_value();
    let bytes = fill.as_ne_bytes();
    let data_type = array.data_type();
    if data_type == &float16() {
        let at: [u8; 2] = bytes.try_into().map_err(|_| Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        })?;
        return Ok(NoData::F32(half::f16::from_ne_bytes(at).to_f32()));
    }
    if data_type == &bfloat16() {
        let at: [u8; 2] = bytes.try_into().map_err(|_| Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        })?;
        return Ok(NoData::F32(half::bf16::from_ne_bytes(at).to_f32()));
    }
    if bytes.len() != format.bytes() {
        return Err(Error::Unsupported {
            path: path.to_string(),
            detail: "the fill value does not hold one sample of the voxel data type".to_string(),
        });
    }
    macro_rules! exact {
        ($width:expr, $type:ty, $variant:ident) => {{
            let at: [u8; $width] = bytes
                .try_into()
                .expect("a checked fill value holds one sample");
            NoData::$variant(<$type>::from_ne_bytes(at))
        }};
    }
    Ok(match format {
        VoxelFormat::U8 => exact!(1, u8, U8),
        VoxelFormat::U16 => exact!(2, u16, U16),
        VoxelFormat::U32 => exact!(4, u32, U32),
        VoxelFormat::U64 => exact!(8, u64, U64),
        VoxelFormat::I8 => exact!(1, i8, I8),
        VoxelFormat::I16 => exact!(2, i16, I16),
        VoxelFormat::I32 => exact!(4, i32, I32),
        VoxelFormat::I64 => exact!(8, i64, I64),
        VoxelFormat::F32 => exact!(4, f32, F32),
        VoxelFormat::F64 => exact!(8, f64, F64),
    })
}

fn valid(range: [f32; 2]) -> Option<Intensity> {
    (range[0].is_finite() && range[1].is_finite() && range[0] < range[1])
        .then(|| Intensity::new(range[0], range[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zarrs::array::{ArrayBuilder, FillValue};
    use zarrs::filesystem::FilesystemStore;

    fn wide_array(
        name: &str,
        data_type: zarrs::array::DataType,
        fill: FillValue,
    ) -> Array<dyn ReadableStorageTraits> {
        let directory = std::env::temp_dir().join(format!("grana-zarr-wide-{name}"));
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
    fn float16_widens_to_f32_with_its_fill() {
        let array = wide_array("f16", float16(), FillValue::from(half::f16::from_f32(1.5)));
        assert_eq!(
            supported_format("wide", &array).expect("float16 is supported"),
            VoxelFormat::F32
        );
        assert_eq!(
            declared_no_data("wide", &array, VoxelFormat::F32).expect("the float16 fill converts"),
            NoData::F32(1.5)
        );
        assert_eq!(
            retrieve(&array, &subset(), "wide").expect("the float16 fill reads"),
            VoxelData::F32(vec![1.5; 4])
        );
    }

    #[test]
    fn float16_subnormal_fill_widens_exactly() {
        let smallest = half::f16::from_f32(5.960_464_5e-8);
        let array = wide_array("f16-subnormal", float16(), FillValue::from(smallest));
        assert_eq!(
            retrieve(&array, &subset(), "wide").expect("the subnormal fill reads"),
            VoxelData::F32(vec![smallest.to_f32(); 4])
        );
    }

    #[test]
    fn bfloat16_widens_to_f32_with_its_fill() {
        let array = wide_array(
            "bf16",
            bfloat16(),
            FillValue::from(half::bf16::from_f32(1.25)),
        );
        assert_eq!(
            supported_format("wide", &array).expect("bfloat16 is supported"),
            VoxelFormat::F32
        );
        assert_eq!(
            declared_no_data("wide", &array, VoxelFormat::F32).expect("the bfloat16 fill converts"),
            NoData::F32(1.25)
        );
        assert_eq!(
            retrieve(&array, &subset(), "wide").expect("the bfloat16 fill reads"),
            VoxelData::F32(vec![1.25; 4])
        );
    }

    #[test]
    fn bool_widens_to_u8_with_its_fill() {
        let array = wide_array("bool", bool(), FillValue::from(true));
        assert_eq!(
            supported_format("wide", &array).expect("bool is supported"),
            VoxelFormat::U8
        );
        assert_eq!(
            declared_no_data("wide", &array, VoxelFormat::U8).expect("the bool fill converts"),
            NoData::U8(1)
        );
        assert_eq!(
            retrieve(&array, &subset(), "wide").expect("the bool fill reads"),
            VoxelData::U8(vec![1; 4])
        );
    }
}
