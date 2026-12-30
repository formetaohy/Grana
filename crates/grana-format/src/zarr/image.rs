use grana_base::sync::Cancel;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use grana_core::{
    Calibration, Census, ChannelInfo, Intensity, Measured, NoData, Pyramid, Statistics, VoxelData,
    VoxelSemantics, name_of, tint_of,
};
use serde_json::{Map, Value};
use zarrs::array::chunk_grid::api::ChunkShapeTraits;
use zarrs::array::{Array, ArrayShardedExt, ArraySubset};
use zarrs::group::Group;
use zarrs::storage::ReadableStorageTraits;

use crate::zarr::Error;
use crate::zarr::axes::{self, Layout};
use crate::zarr::element::Element;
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
    channels: u32,
    no_data: NoData,
}

#[derive(Clone, Copy)]
struct View {
    source: u32,
    component: usize,
    suffix: Option<&'static str>,
}

fn expand(tag: &str, count: u64, element: Element) -> Result<Vec<View>, Error> {
    let total = count
        .checked_mul(element.components() as u64)
        .and_then(|total| u32::try_from(total).ok())
        .ok_or_else(|| Error::Unsupported {
            path: tag.to_string(),
            detail: "the channel axis is too long".to_string(),
        })?;
    let count = total / element.components() as u32;
    let mut views = Vec::with_capacity(total as usize);
    for source in 0..count {
        if element.components() == 2 {
            for (component, suffix) in [(0, "Real"), (1, "Imaginary")] {
                views.push(View {
                    source,
                    component,
                    suffix: Some(suffix),
                });
            }
        } else {
            views.push(View {
                source,
                component: 0,
                suffix: None,
            });
        }
    }
    Ok(views)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Footprint {
    Display,
    Source,
}

#[derive(Clone, Copy)]
pub(crate) enum Sampling<'a> {
    Measured,
    Metadata,
    Channels(&'a [String]),
    Visible,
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
    base: String,
    name: String,
    version: String,
    minor: u32,
    system: Option<String>,
    levels: Vec<LevelArray>,
    warp: grana_warp::Warp,
    pyramid: Pyramid,
    axes: Vec<metadata::Axis>,
    datasets: Vec<metadata::Dataset>,
    systems: Vec<metadata::System>,
    links: Vec<metadata::CoordinateLink>,
    intrinsic: Option<String>,
    counters: Counters,
    identity: Option<u64>,
    cache_identity: OnceLock<Option<u64>>,
    views: Vec<View>,
    element: Element,
    calibration_declared: bool,
    transforms: usize,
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
        Self::open_based(root, group, group, Sampling::Measured)
    }

    pub fn open_spatial(root: Root, group: &str) -> Result<Self, Error> {
        Self::open_based(root, group, "/", Sampling::Measured)
    }

    pub fn open_root_channels(root: Root, group: &str, channels: &[String]) -> Result<Self, Error> {
        Self::open_based(root, group, group, Sampling::Channels(channels))
    }

    pub fn open_root_visible(root: Root, group: &str) -> Result<Self, Error> {
        Self::open_based(root, group, group, Sampling::Visible)
    }

    pub fn open_root_metadata(root: Root, group: &str) -> Result<Self, Error> {
        Self::open_based(root, group, group, Sampling::Metadata)
    }

    pub fn open_spatial_metadata(root: Root, group: &str) -> Result<Self, Error> {
        Self::open_based(root, group, "/", Sampling::Metadata)
    }

    fn open_based(
        root: Root,
        group: &str,
        base: &str,
        sampling: Sampling<'_>,
    ) -> Result<Self, Error> {
        let attributes = crate::zarr::hcs::attributes(&root, group)?;
        let fields = crate::zarr::hcs::fields(&attributes);
        if fields.contains_key("multiscales") {
            let image =
                GroupImage::open(&root, group, attributes, Footprint::Display, base, sampling)?;
            return Ok(Self {
                kind: Kind::Group(Box::new(image)),
            });
        }
        if fields.contains_key("scene") {
            let scene = Scene::open(
                root,
                group,
                &attributes,
                !matches!(sampling, Sampling::Metadata),
            )?;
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
        coord: grana_core::BrickCoord,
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

    pub fn version(&self) -> Option<&str> {
        match &self.kind {
            Kind::Group(image) => Some(image.version()),
            Kind::Scene(_) => Some("0.6"),
        }
    }

    pub fn scene_info(&self) -> Option<crate::zarr::SceneInfo> {
        match &self.kind {
            Kind::Group(_) => None,
            Kind::Scene(scene) => Some(scene.info().clone()),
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

    pub fn is_spatial(&self) -> Result<bool, Error> {
        match &self.kind {
            Kind::Group(image) => image.is_spatial(),
            Kind::Scene(_) => Ok(false),
        }
    }

    pub fn spatial_system(&self) -> Option<&str> {
        match &self.kind {
            Kind::Group(image) => image.spatial_system(),
            Kind::Scene(_) => None,
        }
    }

    pub fn spatial_shapes(&self, name: &str) -> Result<crate::zarr::Shapes, Error> {
        match &self.kind {
            Kind::Group(image) => image.spatial_shapes(name),
            Kind::Scene(_) => Err(Error::Unsupported {
                path: "/".to_string(),
                detail: "the dataset is not a SpatialData store".to_string(),
            }),
        }
    }

    pub fn spatial_points(&self, name: &str) -> Result<Vec<[f64; 3]>, Error> {
        match &self.kind {
            Kind::Group(image) => image.spatial_points(name),
            Kind::Scene(_) => Err(Error::Unsupported {
                path: "/".to_string(),
                detail: "the dataset is not a SpatialData store".to_string(),
            }),
        }
    }

    pub fn tables(&self) -> Result<crate::zarr::Tables, Error> {
        match &self.kind {
            Kind::Group(image) => image.tables(),
            Kind::Scene(_) => Ok(crate::zarr::Tables::empty()),
        }
    }

    pub fn elements(&self) -> Result<crate::zarr::Elements, Error> {
        match &self.kind {
            Kind::Group(image) => image.elements(),
            Kind::Scene(_) => Ok(crate::zarr::Elements::empty()),
        }
    }

    pub fn pyramid(&self) -> &Pyramid {
        match &self.kind {
            Kind::Group(image) => image.pyramid(),
            Kind::Scene(scene) => scene.pyramid(),
        }
    }

    pub fn warp(&self) -> &grana_warp::Warp {
        match &self.kind {
            Kind::Group(image) => image.warp(),
            Kind::Scene(scene) => scene.warp(),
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

    pub(crate) fn axes(&self) -> &[metadata::Axis] {
        match &self.kind {
            Kind::Group(image) => image.axes(),
            Kind::Scene(_) => &[],
        }
    }

    pub(crate) fn systems(&self) -> &[metadata::System] {
        match &self.kind {
            Kind::Group(image) => image.systems(),
            Kind::Scene(scene) => scene.systems(),
        }
    }

    pub(crate) fn transforms(&self) -> usize {
        match &self.kind {
            Kind::Group(image) => image.transforms,
            Kind::Scene(scene) => scene.transforms(),
        }
    }

    pub(crate) fn calibration_declared(&self) -> bool {
        match &self.kind {
            Kind::Group(image) => image.calibration_declared,
            Kind::Scene(_) => false,
        }
    }
}

impl GroupImage {
    pub fn open_group(path: &Path, group: &str) -> Result<Self, Error> {
        let root = Root::local(path)?;
        let attributes = crate::zarr::hcs::attributes(&root, group)?;
        Self::open(
            &root,
            group,
            attributes,
            Footprint::Display,
            group,
            Sampling::Measured,
        )
    }

    pub(crate) fn open_member(root: &Root, group: &str, measured: bool) -> Result<Self, Error> {
        let attributes = crate::zarr::hcs::attributes(root, group)?;
        let sampling = match measured {
            true => Sampling::Measured,
            false => Sampling::Metadata,
        };
        Self::open(root, group, attributes, Footprint::Source, group, sampling)
    }

    pub(crate) fn open(
        root: &Root,
        group: &str,
        attributes: Map<String, Value>,
        footprint: Footprint,
        base: &str,
        sampling: Sampling<'_>,
    ) -> Result<Self, Error> {
        let tag = root.tag(group);
        let metadata = metadata::parse(root, group, &attributes)?;
        let datasets = match footprint {
            Footprint::Display => &metadata.datasets,
            Footprint::Source => &metadata.source.datasets,
        };
        let readable: Arc<dyn ReadableStorageTraits> = root.readable();
        let paths = datasets
            .iter()
            .map(|dataset| crate::zarr::hcs::join(group, &dataset.path))
            .collect::<Vec<_>>();
        let arrays = match root.is_remote() && paths.len() > 1 {
            true => {
                use rayon::prelude::*;

                root.parallel(paths.len(), || {
                    paths
                        .par_iter()
                        .map(|path| open_array(readable.clone(), path))
                        .collect::<Result<Vec<_>, Error>>()
                })?
            }
            false => paths
                .iter()
                .map(|path| open_array(readable.clone(), path))
                .collect::<Result<Vec<_>, Error>>()?,
        };
        let mut levels = Vec::with_capacity(datasets.len());
        let mut channel_count = None;
        let mut frames = None;
        let mut interval = None;
        let mut element = None;
        let mut no_data = None;
        for ((dataset, array_path), array) in datasets.iter().zip(paths).zip(arrays) {
            let array = Arc::new(array);
            if metadata.label_image {
                crate::zarr::element::label_type(&array_path, array.data_type())?;
            }
            let level_element = crate::zarr::element::of(&tag, &array)?;
            match element {
                None => element = Some(level_element),
                Some(known) if known != level_element => {
                    return Err(Error::Unsupported {
                        path: tag.clone(),
                        detail: "the resolution levels disagree on the voxel data type".to_string(),
                    });
                }
                Some(_) => {}
            }
            let level_no_data = crate::zarr::element::no_data(&array_path, &array, level_element)?;
            match no_data {
                None => no_data = Some(level_no_data),
                Some(known) if !known.same(level_no_data) => {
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
            let (unit, channels) = unit_shape(&array_path, &array, &layout)?;
            levels.push(LevelArray {
                path: array_path.clone(),
                unit,
                channels,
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
        let element = element.expect("a multiscale image has at least one dataset");
        let no_data = no_data.expect("a multiscale image has at least one dataset");
        let count = levels
            .first()
            .expect("a multiscale image has at least one level")
            .layout
            .channel_count();
        let views = expand(&root.tag(group), count, element)?;
        let semantics = if metadata.label_image {
            VoxelSemantics::Label
        } else {
            VoxelSemantics::Scalar
        };
        let origin = root.tag(group);
        let warp = match (footprint, metadata.field.as_ref()) {
            (Footprint::Display, Some(spec)) => crate::zarr::field::load(root, group, spec)
                .map_err(|error| match error {
                    Error::Unsupported { detail, .. } => Error::Unsupported {
                        path: origin.clone(),
                        detail,
                    },
                    other => other,
                })?,
            (Footprint::Source, Some(_)) if metadata.source.name.is_none() => {
                return Err(Error::Unsupported {
                    path: origin.clone(),
                    detail: "a scene member carries a displacement field, which the scene \
                             placement does not honour"
                        .to_string(),
                });
            }
            _ => grana_warp::Warp::IDENTITY,
        };
        let digest = match sampling {
            Sampling::Measured | Sampling::Channels(_) | Sampling::Visible => {
                dataset_digest(root, &levels)?
            }
            Sampling::Metadata => None,
        };
        let mut identity = digest.map(|digest| crate::zarr::identity::fold(&origin, digest));
        if !warp.identity() {
            identity =
                identity.map(|held| crate::zarr::witness::mix(held, &warp.digest().to_le_bytes()));
        }
        let counters = Counters::new();
        let channel_set = ChannelSet {
            store: Store {
                counters: &counters,
                identity,
            },
            origin: &origin,
            metadata: &metadata.channels,
            element,
            no_data,
            levels: &levels,
            views: &views,
        };
        let channels = channels(channel_set, semantics, sampling)?;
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
        let mut orientations = [None; 3];
        for axis in &metadata.axes {
            if axis.kind() == crate::zarr::metadata::AxisKind::Space
                && let Some(component) = axes::component(axis.name())
            {
                orientations[component] = axis.orientation();
            }
        }
        Ok(Self {
            root: root.clone(),
            group: group.to_string(),
            base: base.to_string(),
            name,
            version: metadata.version,
            minor: metadata.minor,
            system: metadata.system.clone(),
            levels,
            warp,
            pyramid: Pyramid::placed(
                level_metadata,
                stored,
                channels,
                frames,
                interval,
                placement,
                calibration,
            )
            .with_orientations(orientations),
            axes: metadata.axes,
            datasets: datasets.clone(),
            systems: metadata.systems,
            links: metadata.links,
            intrinsic: metadata.source.name,
            counters,
            identity,
            cache_identity: OnceLock::new(),
            views,
            element,
            calibration_declared: metadata.calibration.is_some(),
            transforms: metadata.transforms,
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
        let metadata = metadata::parse(root, group, opened.attributes())?;
        let dataset = metadata
            .datasets
            .first()
            .expect("a multiscale image lists a dataset");
        let array_path = crate::zarr::hcs::join(group, &dataset.path);
        let array = open_array(root.readable(), &array_path)?;
        let element = crate::zarr::element::of(&tag, &array)?;
        let layout = axes::layout(&metadata.axes, array.shape(), dataset)
            .map_err(|detail| Error::Unsupported { path: tag, detail })?;
        let views = expand(&array_path, layout.channel_count(), element)?;
        let channels =
            u32::try_from(views.len()).expect("an expanded view list fits the channel range");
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

    pub(crate) fn links(&self) -> &[metadata::CoordinateLink] {
        &self.links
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

    fn cache_identity(&self) -> Option<u64> {
        *self.cache_identity.get_or_init(|| {
            if self.identity.is_some() {
                return self.identity;
            }
            let digest = dataset_digest(&self.root, &self.levels).ok().flatten()?;
            let origin = self.root.tag(&self.group);
            let mut identity = crate::zarr::identity::fold(&origin, digest);
            if !self.warp.identity() {
                identity = crate::zarr::witness::mix(identity, &self.warp.digest().to_le_bytes());
            }
            Some(identity)
        })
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
        let source = self.views[channel].source;
        let ranges = level
            .layout
            .ranges(u64::from(time), u64::from(source), x, y, z);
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
        crate::zarr::label::read_at(&self.root, &self.base, &frame)
    }

    pub fn tables(&self) -> Result<crate::zarr::Tables, Error> {
        crate::zarr::tables::read_at(&self.root, &self.base)
    }

    pub fn elements(&self) -> Result<crate::zarr::Elements, Error> {
        crate::zarr::spatial::read_at(&self.root, &self.base)
    }

    pub fn is_spatial(&self) -> Result<bool, Error> {
        Ok(crate::zarr::group_kind(&self.root)? == crate::zarr::GroupKind::Spatial)
    }

    pub fn spatial_system(&self) -> Option<&str> {
        self.system.as_deref()
    }

    fn spatial_element(&self, kind: &str, name: &str) -> Result<String, Error> {
        let group = crate::zarr::hcs::join(&self.base, kind);
        let element = crate::zarr::hcs::join(&group, name);
        if zarrs::group::Group::open(self.root.listable(), &element).is_err() {
            let mut available = self.root.children_optional(&group)?.unwrap_or_default();
            available.sort();
            let available = match available.is_empty() {
                true => String::new(),
                false => format!("; available: {}", available.join(", ")),
            };
            return Err(Error::Unsupported {
                path: self.root.tag(&element),
                detail: format!(
                    "the SpatialData store holds no {kind} element `{name}`{available}"
                ),
            });
        }
        Ok(element)
    }

    pub fn spatial_shapes(&self, name: &str) -> Result<crate::zarr::Shapes, Error> {
        if !self.is_spatial()? {
            return Err(Error::Unsupported {
                path: self.root.tag(&self.group),
                detail: "the dataset is not a SpatialData store".to_string(),
            });
        }
        let element = self.spatial_element("shapes", name)?;
        crate::zarr::spatial::shape_element(&self.root, &element, name, self.spatial_system())
    }

    pub fn spatial_points(&self, name: &str) -> Result<Vec<[f64; 3]>, Error> {
        if !self.is_spatial()? {
            return Err(Error::Unsupported {
                path: self.root.tag(&self.group),
                detail: "the dataset is not a SpatialData store".to_string(),
            });
        }
        let element = self.spatial_element("points", name)?;
        crate::zarr::spatial::point_positions(&self.root, &element, name, self.spatial_system())
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn warp(&self) -> &grana_warp::Warp {
        &self.warp
    }

    fn empty(
        &self,
        time: u32,
        level: usize,
        coord: grana_core::BrickCoord,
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
        let grid = grana_core::BrickGrid::new(held.layout.extent);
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
        let view = self.views[channel];
        let ranges = [x.clone(), y.clone(), z.clone()];
        let unit = crate::zarr::tile::Unit {
            identity: self.cache_identity(),
            level: index,
            array: &level.array,
            layout: &level.layout,
            path: &level.path,
            shape: level.unit,
            channels: level.channels,
            no_data: level.no_data,
            element: self.element,
        };
        let data = crate::zarr::tile::read(
            &unit,
            time,
            view.source,
            view.component as u32,
            &ranges,
            &self.counters,
        )?;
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

const MANIFEST_LIMIT: u64 = 256;
const REMOTE_MANIFEST_LIMIT: u64 = 16;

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
    let location = root.display();
    if location.starts_with("s3://") {
        let listing = s3_listing(&location, levels)?;
        hash = crate::zarr::witness::mix(hash, &listing.to_le_bytes());
        return Ok(Some(hash));
    }
    let mut budget = match root.is_remote() {
        true => REMOTE_MANIFEST_LIMIT,
        false => MANIFEST_LIMIT,
    };
    for (index, level) in levels.iter().enumerate() {
        let remaining = (levels.len() - index) as u64;
        let quota = budget.div_ceil(remaining).max(1);
        let keys = sample_keys(&level.array, quota);
        budget = budget.saturating_sub(keys.len() as u64);
        let Some(stamp) = root.witness(&level.path).stamp(keys.into_iter())? else {
            return Ok(None);
        };
        hash = crate::zarr::witness::mix(hash, &stamp.to_le_bytes());
    }
    Ok(Some(hash))
}

fn s3_listing(location: &str, levels: &[LevelArray]) -> Result<u64, Error> {
    let client = grana_net::Client::shared();
    let mut hash = crate::zarr::witness::START;
    for level in levels {
        let prefix = format!(
            "{}/{}",
            location.trim_end_matches('/'),
            level.path.trim_matches('/')
        );
        let objects = client.list_objects(&prefix).map_err(|error| Error::Read {
            array: location.to_string(),
            detail: error.to_string(),
        })?;
        hash = crate::zarr::witness::mix(hash, level.path.as_bytes());
        hash = crate::zarr::witness::mix(hash, &(objects.len() as u64).to_le_bytes());
        for object in objects {
            hash = crate::zarr::witness::mix(hash, object.key.as_bytes());
            hash = crate::zarr::witness::mix(hash, &object.size.to_le_bytes());
            if let Some(etag) = &object.etag {
                hash = crate::zarr::witness::mix(hash, &[1]);
                hash = crate::zarr::witness::mix(hash, etag.as_bytes());
            } else {
                hash = crate::zarr::witness::mix(hash, &[0]);
            }
        }
    }
    Ok(hash)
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

fn unit_shape(
    path: &str,
    array: &Array<dyn ReadableStorageTraits>,
    layout: &Layout,
) -> Result<([u32; 3], u32), Error> {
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
    Ok((layout.spatial(&shape), layout.chunk_channels(&shape)))
}

struct ChannelSet<'a> {
    store: Store<'a>,
    origin: &'a str,
    metadata: &'a [ChannelMetadata],
    element: Element,
    no_data: NoData,
    levels: &'a [LevelArray],
    views: &'a [View],
}

fn channels(
    set: ChannelSet<'_>,
    semantics: VoxelSemantics,
    sampling: Sampling<'_>,
) -> Result<Vec<ChannelInfo>, Error> {
    let ChannelSet {
        store,
        origin,
        metadata,
        element,
        no_data,
        levels,
        views,
    } = set;
    let stored = levels
        .first()
        .map(|level| level.layout.channel_count())
        .and_then(|count| u32::try_from(count).ok())
        .expect("a multiscale image holds one to 4G channels");
    let frames = levels
        .first()
        .map(|level| level.layout.frame_count())
        .expect("a multiscale image holds at least one level");
    if !metadata.is_empty() && metadata.len() != stored as usize {
        return Err(Error::Metadata {
            path: origin.to_string(),
            detail: format!(
                "the omero metadata describes {} channels but the image has {stored}",
                metadata.len()
            ),
        });
    }
    let format = element.format();
    (0..views.len() as u32)
        .map(|index| {
            let view = views[index as usize];
            let metadata = metadata.get(view.source as usize);
            let prior = metadata.map(|metadata| metadata.prior).unwrap_or_default();
            let name = metadata
                .and_then(|metadata| metadata.label.clone())
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| name_of(view.source));
            let name = match view.suffix {
                Some(suffix) => format!("{name} {suffix}"),
                None => name,
            };
            let tint = metadata
                .map(|metadata| metadata.tint)
                .unwrap_or_else(|| tint_of(index));
            let appearance = metadata.and_then(|metadata| metadata.appearance.clone());
            let sampled = match sampling {
                Sampling::Measured => true,
                Sampling::Metadata => false,
                Sampling::Channels(names) => names.iter().any(|held| held == &name),
                Sampling::Visible => appearance
                    .as_ref()
                    .is_none_or(grana_core::Appearance::enabled),
            };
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
            let omero_window = metadata
                .and_then(|metadata| metadata.window)
                .and_then(valid)
                .filter(|window| {
                    !(window.min() == 0.0 && window.max() == format.display_maximum())
                });
            if !sampled {
                let extent = format.display_maximum();
                let statistics = Statistics::declared(
                    Intensity::new(0.0, extent.max(1.0)),
                    match semantics {
                        VoxelSemantics::Label => VoxelSemantics::Label,
                        other => other,
                    },
                );
                let info = ChannelInfo::new(name, tint, statistics, format);
                let info = info.with_no_data(no_data);
                let info = info.with_illumination(prior.illumination);
                let info = match appearance {
                    Some(appearance) => info.with_appearance(appearance),
                    None => info,
                };
                return Ok(match omero_window {
                    Some(window) => info.with_window(window),
                    None => info,
                });
            }
            let sampled =
                sample_range(store, levels, element, view, frames, no_data)?.ok_or_else(|| {
                    Error::Metadata {
                        path: origin.to_string(),
                        detail: format!("the channel {index} exposes no voxel to census"),
                    }
                })?;
            let statistics = if semantics == VoxelSemantics::Label {
                match sampled.labels() {
                    Some(labels) => Statistics::labelled(labels),
                    None if sampled.statistics().semantics() == VoxelSemantics::Presence => {
                        Statistics::labelled(1)
                    }
                    None => Statistics::declared(sampled.statistics().intensity(), semantics)
                        .with_noise(sampled.statistics().noise()),
                }
            } else {
                match sampled.labels() {
                    Some(labels) => Statistics::labelled(labels),
                    None => sampled.statistics(),
                }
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
            Ok(match omero_window {
                Some(window) => info.with_window(window),
                None => info,
            })
        })
        .collect()
}

fn sample_range(
    store: Store<'_>,
    levels: &[LevelArray],
    element: Element,
    view: View,
    frames: u32,
    no_data: NoData,
) -> Result<Option<Measured>, Error> {
    let thin = levels
        .first()
        .is_some_and(|level| level.layout.extent.z() == 1);
    let index = match thin {
        true => 0,
        false => levels.len() - 1,
    };
    let level = &levels[index];
    let unit = crate::zarr::tile::Unit {
        identity: store.identity,
        level: index,
        array: &level.array,
        layout: &level.layout,
        path: &level.path,
        shape: level.unit,
        channels: level.channels,
        no_data: level.no_data,
        element,
    };
    let mut census = Census::of(level.layout.extent, frames);
    let measured = census.measure(no_data.declared(), |time, ranges| {
        crate::zarr::tile::read(
            &unit,
            time,
            view.source,
            view.component as u32,
            &ranges,
            store.counters,
        )
    })?;
    Ok(Some(measured))
}

fn valid(range: [f32; 2]) -> Option<Intensity> {
    (range[0].is_finite() && range[1].is_finite() && range[0] < range[1])
        .then(|| Intensity::new(range[0], range[1]))
}
