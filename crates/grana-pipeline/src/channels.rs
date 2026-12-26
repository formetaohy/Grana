mod classifier;
mod distance;
mod operator;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use grana_base::sync::{Cancel, Mutex};

use grana_base::fault::Fault;
use grana_core::{
    BrickCoord, BrickData, BrickGrid, ChannelInfo, ChannelSet, Extent, Intensity, Level, NoData,
    Pyramid, VoxelData, blank_brick, pad_brick,
};
use grana_image::{Format, Image, Labels, Metric};
use grana_object::Mask;
use grana_optics::{KernelBank, Psf};
use grana_restore::{Job as RestoreJob, Restorer};
use grana_scene::{DerivedSpec, MaskChannel, Operation, Registration, Scene, Term};
use grana_warp::{Warp, Warps};
use rayon::prelude::*;

use operator::RegionSource;

const TILE: u32 = 64;
const TILE_LIMIT: usize = 16;
const TILE_BATCH: usize = 6;
const HALO_GROWTH_LIMIT: u32 = 32;
const BLEACH_WINDOW: u32 = 32;
const BLEACH_PLANES: u32 = 4;
const BLEACH_FRAMES: u32 = 32;
const BLEACH_PERCENTILE: usize = 99;

#[derive(Debug, thiserror::Error)]
pub enum ChannelsError {
    #[error(transparent)]
    Image(#[from] grana_image::Error),
    #[error("{0}")]
    Derived(Fault),
}

impl ChannelsError {
    fn derived(fault: Fault) -> Self {
        Self::Derived(fault)
    }
}

impl From<ChannelsError> for String {
    fn from(error: ChannelsError) -> Self {
        error.to_string()
    }
}

impl From<ChannelsError> for Fault {
    fn from(error: ChannelsError) -> Self {
        match error {
            ChannelsError::Image(error) => Fault::external(error.to_string()),
            ChannelsError::Derived(fault) => fault,
        }
    }
}

impl ChannelsError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Image(error) => error.retryable(),
            Self::Derived(_) => true,
        }
    }
}

enum Kind {
    Mask(Arc<MaskChannel>),
    Restore(RestoreChannel),
    Operator,
    Distance(distance::DistanceChannel),
    Bleach {
        source: usize,
        factors: Result<Arc<[f32]>, Fault>,
    },
    Plugin {
        pinned: grana_plugin_api::Pinned,
        params: Arc<[f32]>,
    },
}

struct Node {
    spec: DerivedSpec,
    kind: Kind,
}

struct Site<'a> {
    source: &'a dyn RegionSource,
    time: u32,
    level: usize,
    info: Level,
    warps: &'a Warps,
}

struct RestoredTile {
    key: (u32, u32, u64, [u32; 3]),
    core: [Range<u32>; 3],
    ranges: [Range<u32>; 3],
    values: Vec<f32>,
}

impl RestoredTile {
    fn axis_weight(&self, axis: usize, position: u32) -> f32 {
        let core = &self.core[axis];
        let cover = &self.ranges[axis];
        let centre = position as f32 + 0.5;
        if position < core.start {
            ramp(centre, cover.start as f32, core.start as f32)
        } else if position >= core.end {
            ramp(centre, cover.end as f32, core.end as f32)
        } else {
            1.0
        }
    }
}

fn ramp(value: f32, edge: f32, inner: f32) -> f32 {
    let span = inner - edge;
    if span <= 0.0 {
        return 1.0;
    }
    let t = ((value - edge) / span).clamp(0.0, 1.0);
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

struct RestoreChannel {
    source: usize,
    psf: Psf,
    iterations: u32,
    registration: u64,
    banks: Mutex<HashMap<u32, Arc<KernelBank>>>,
    tiles: Mutex<Vec<Arc<RestoredTile>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    stored: usize,
    derived: usize,
    specs: u64,
    registration: u64,
}

impl Layout {
    pub fn channels(&self) -> usize {
        self.stored + self.derived
    }

    pub fn digest(self) -> u64 {
        let mut digest = grana_geometry::Digest::new();
        digest.mix(self.stored as u64);
        digest.mix(self.derived as u64);
        digest.mix(self.specs);
        digest.mix(self.registration);
        digest.finish()
    }
}

fn spec_digest<'a>(specs: impl IntoIterator<Item = &'a DerivedSpec>) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    for spec in specs {
        spec.source().hash(&mut hasher);
        spec.name().hash(&mut hasher);
        spec.tint().map(f32::to_bits).hash(&mut hasher);
        spec.intensity().min().to_bits().hash(&mut hasher);
        spec.intensity().max().to_bits().hash(&mut hasher);
        match spec.operation() {
            Operation::Mask { set } => set.raw().hash(&mut hasher),
            Operation::Restore(restore) => {
                restore.psf().digest().hash(&mut hasher);
                restore.iterations().hash(&mut hasher);
            }
            Operation::Smooth(smooth) => smooth.sigma().to_bits().hash(&mut hasher),
            Operation::Threshold(threshold) => threshold.threshold().to_bits().hash(&mut hasher),
            Operation::Median(median) => median.radius().to_bits().hash(&mut hasher),
            Operation::Morphology(morphology) => {
                morphology.kind().code().hash(&mut hasher);
                morphology.radius().to_bits().hash(&mut hasher);
            }
            Operation::Enhance(enhancement) => {
                enhancement.kind().code().hash(&mut hasher);
                enhancement.sigma().to_bits().hash(&mut hasher);
            }
            Operation::Background(background) => background.radius().to_bits().hash(&mut hasher),
            Operation::Ratio(ratio) => ratio.denominator().hash(&mut hasher),
            Operation::Linear(linear) => {
                for term in linear.terms() {
                    term.channel().hash(&mut hasher);
                    term.coefficient().to_bits().hash(&mut hasher);
                }
                linear.offset().to_bits().hash(&mut hasher);
            }
            Operation::Stain(stain) => {
                stain.kind().code().hash(&mut hasher);
                for channel in stain.channels() {
                    channel.hash(&mut hasher);
                }
            }
            Operation::Boolean(boolean) => {
                boolean.operator().code().hash(&mut hasher);
                for channel in boolean.channels() {
                    channel.hash(&mut hasher);
                }
            }
            Operation::Bleach => 0u8.hash(&mut hasher),
            Operation::Plugin(plugin) => {
                plugin.pinned().name().hash(&mut hasher);
                plugin.pinned().digest().bytes().hash(&mut hasher);
                for param in plugin.params() {
                    param.to_bits().hash(&mut hasher);
                }
            }
            Operation::PixelClassifier(classifier) => {
                for channel in classifier.channels() {
                    channel.hash(&mut hasher);
                }
                classifier.sigma().map(f32::to_bits).hash(&mut hasher);
                for name in classifier.classes() {
                    name.hash(&mut hasher);
                }
                classifier.target().hash(&mut hasher);
                classifier.output().code().hash(&mut hasher);
                for stroke in classifier.strokes() {
                    stroke.frame().hash(&mut hasher);
                    stroke.class().code().hash(&mut hasher);
                    stroke.is_correction().hash(&mut hasher);
                    stroke.radius().to_bits().hash(&mut hasher);
                    stroke.points().len().hash(&mut hasher);
                    for point in stroke.points() {
                        for value in point {
                            value.to_bits().hash(&mut hasher);
                        }
                    }
                }
                match classifier.model() {
                    Some(model) => {
                        true.hash(&mut hasher);
                        for value in model.mean() {
                            value.to_bits().hash(&mut hasher);
                        }
                        for value in model.scale() {
                            value.to_bits().hash(&mut hasher);
                        }
                        for class in model.weights() {
                            for value in class {
                                value.to_bits().hash(&mut hasher);
                            }
                        }
                        for value in model.bias() {
                            value.to_bits().hash(&mut hasher);
                        }
                    }
                    None => false.hash(&mut hasher),
                }
            }
            Operation::Distance(distance) => {
                distance.max_distance().to_bits().hash(&mut hasher);
                distance.set().map(|set| set.raw()).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

pub struct Channels {
    reader: Arc<Image>,
    derived: Vec<Node>,
    pyramid: Pyramid,
    metric: Option<Metric>,
    registration: Registration,
    measured: Vec<bool>,
}

impl Channels {
    pub fn analysis(reader: Arc<Image>, scene: &Scene) -> Self {
        let metric = Metric::of(scene.dataset.pyramid());
        let pyramid = metric.as_ref().map_or_else(
            || scene.dataset.pyramid().clone(),
            |metric| metric.pyramid().clone(),
        );
        let measured = (0..pyramid.channel_count())
            .map(|channel| {
                scene
                    .channels
                    .get(channel)
                    .is_none_or(|state| state.enabled)
            })
            .collect();
        let mut channels = Self {
            pyramid,
            reader,
            derived: Vec::new(),
            metric,
            registration: scene.registration().clone(),
            measured,
        };
        channels.derived = channels.derive(scene);
        channels
    }

    pub fn render(reader: Arc<Image>, scene: &Scene) -> Self {
        let measured = vec![true; scene.dataset.pyramid().channel_count()];
        let mut channels = Self {
            pyramid: scene.dataset.pyramid().clone(),
            reader,
            derived: Vec::new(),
            metric: None,
            registration: scene.registration().clone(),
            measured,
        };
        channels.derived = channels.derive(scene);
        channels
    }

    pub fn stored(reader: Arc<Image>) -> Self {
        let pyramid = reader.pyramid().clone();
        let measured = vec![true; pyramid.channel_count()];
        Self {
            pyramid,
            reader,
            derived: Vec::new(),
            metric: None,
            registration: Registration::default(),
            measured,
        }
    }

    pub fn measured(&self) -> &[bool] {
        &self.measured
    }

    pub fn image(&self) -> &Image {
        &self.reader
    }

    pub fn image_shared(&self) -> Arc<Image> {
        Arc::clone(&self.reader)
    }

    pub fn identity(&self) -> Option<u64> {
        self.reader.identity()
    }

    pub fn hollow(&self, level: usize, time: u32) -> Option<Vec<u64>> {
        if !self.derived.is_empty()
            || self.registration.aligned()
            || level >= self.reader.pyramid().level_count()
        {
            return None;
        }
        self.reader.hollow(level, time)
    }

    pub fn save_hollow(&self, level: usize, time: u32, words: &[u64]) {
        if !self.derived.is_empty()
            || self.registration.aligned()
            || level >= self.reader.pyramid().level_count()
        {
            return;
        }
        self.reader.save_hollow(level, time, words);
    }

    pub fn source_stamp(
        &self,
        time: u32,
        channel: usize,
        z: Range<u32>,
    ) -> Result<Option<u64>, ChannelsError> {
        if channel >= self.stored_channels() {
            return Ok(None);
        }
        self.reader
            .stamp(time, 0, channel, z)
            .map_err(ChannelsError::Image)
    }

    pub fn pyramid(&self) -> &Pyramid {
        &self.pyramid
    }

    pub fn no_data(&self) -> Vec<Option<grana_core::NoData>> {
        self.pyramid
            .channels()
            .iter()
            .map(grana_core::ChannelInfo::no_data)
            .collect()
    }

    pub fn decode(&self) -> Option<grana_image::Decode> {
        self.reader.decode()
    }

    pub fn layout(&self) -> Layout {
        Layout {
            stored: self.stored_channels(),
            derived: self.derived.len(),
            specs: spec_digest(self.derived.iter().map(|node| &node.spec)),
            registration: self.registration.digest(),
        }
    }

    pub fn digest(&self) -> u64 {
        let mut digest = grana_geometry::Digest::new();
        match self.reader.identity() {
            Some(identity) => {
                digest.flag(true);
                digest.mix(identity);
            }
            None => {
                digest.flag(false);
                digest.mix(Arc::as_ptr(&self.reader).addr() as u64);
            }
        }
        digest.mix(self.reader.pyramid().digest());
        digest.mix(self.pyramid.digest());
        digest.flag(self.metric.is_some());
        if let Some(metric) = &self.metric {
            digest.mix(metric.pyramid().digest());
        }
        digest.mix(self.registration.digest());
        digest.mix(self.layout().digest());
        for node in &self.derived {
            match &node.kind {
                Kind::Mask(mask) => {
                    digest.mix(1);
                    digest.mix(mask.stamp());
                    digest.mix(mask.source() as u64);
                    digest.real(mask.radius());
                }
                Kind::Bleach { source, factors } => {
                    digest.mix(2);
                    digest.mix(*source as u64);
                    match factors {
                        Ok(factors) => {
                            digest.flag(true);
                            digest.mix(factors.len() as u64);
                            for factor in factors.iter() {
                                digest.mix(u64::from(factor.to_bits()));
                            }
                        }
                        Err(fault) => {
                            digest.flag(false);
                            let detail = fault.to_string();
                            digest.mix(detail.len() as u64);
                            for byte in detail.as_bytes() {
                                digest.mix(u64::from(*byte));
                            }
                        }
                    }
                }
                Kind::Restore(_) => digest.mix(3),
                Kind::Operator => digest.mix(4),
                Kind::Distance(distance) => {
                    digest.mix(6);
                    digest.mix(distance.source() as u64);
                    digest.real(distance.max_distance());
                    digest.mix(distance.stamp());
                }
                Kind::Plugin { pinned, params } => {
                    digest.mix(5);
                    for byte in pinned.name().as_bytes() {
                        digest.mix(u64::from(*byte));
                    }
                    for byte in pinned.digest().bytes() {
                        digest.mix(u64::from(byte));
                    }
                    for param in params.iter() {
                        digest.mix(u64::from(param.to_bits()));
                    }
                }
            }
        }
        digest.finish()
    }

    pub fn matches(&self, scene: &Scene) -> bool {
        let derived = scene.derived_shared();
        self.derived.len() == derived.len()
            && spec_digest(self.derived.iter().map(|node| &node.spec))
                == spec_digest(derived.iter().map(|spec| spec.as_ref()))
            && self.registration.digest() == scene.registration().digest()
    }

    pub fn name(&self) -> &str {
        self.reader.name()
    }

    pub fn format(&self) -> Option<Format> {
        self.reader.format()
    }

    pub fn labels(&self) -> Result<Labels, grana_image::Error> {
        self.reader.labels()
    }

    pub fn restored_range(
        &self,
        source: usize,
        psf: Psf,
        iterations: u32,
        cancel: &Cancel,
    ) -> Result<Intensity, ChannelsError> {
        let stored = self.stored_channels();
        if source >= stored {
            return Err(ChannelsError::derived(Fault::RestoreStored));
        }
        let info = self.level(0)?;
        let extent = info.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        let ranges = [0, 1, 2].map(|axis| {
            let window = limits[axis].min(TILE);
            let start = (limits[axis] - window) / 2;
            start..start + window
        });
        let restore = RestoreChannel::new(source, psf, iterations, self.registration.digest());
        let identity = Warps::default();
        let reader = ChannelSource {
            channels: self,
            time: 0,
            level: 0,
            warps: &identity,
            cancel,
        };
        let site = Site {
            source: &reader,
            time: 0,
            level: 0,
            info,
            warps: &identity,
        };
        let data = restore.region(&site, &ranges, cancel)?;
        let range = data.range();
        let fundus = self.reader.pyramid().channels()[source].intensity();
        let min = range.min().min(fundus.min());
        let max = (range.max() * 1.35).max(fundus.max());
        if !(min.is_finite() && max.is_finite() && min < max) {
            return Err(ChannelsError::derived(Fault::RestoreIntensity));
        }
        Ok(Intensity::new(min, max))
    }

    pub fn ratio_range(
        &self,
        numerator: usize,
        denominator: usize,
        cancel: &Cancel,
    ) -> Result<Intensity, ChannelsError> {
        let channels = self.channels();
        if numerator >= channels || denominator >= channels || numerator == denominator {
            return Err(ChannelsError::derived(Fault::RatioChannels));
        }
        let info = self.level(0)?;
        let extent = info.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        let ranges = [0, 1, 2].map(|axis| {
            let window = limits[axis].min(TILE);
            let start = (limits[axis] - window) / 2;
            start..start + window
        });
        let up = self.read_region(0, 0, numerator, &ranges, &Warps::default(), cancel)?;
        let down = self.read_region(0, 0, denominator, &ranges, &Warps::default(), cancel)?;
        let mut up_values = vec![0.0f32; up.voxel_count()];
        up.write_values(&mut up_values);
        let mut down_values = vec![0.0f32; down.voxel_count()];
        down.write_values(&mut down_values);
        let mut max = 0.0f32;
        for (up, down) in up_values.iter().zip(&down_values) {
            if *down > 0.0 {
                max = max.max(up / down);
            }
        }
        Ok(Intensity::new(0.0, if max > 0.0 { max } else { 1.0 }))
    }

    pub fn enhancement_range(
        &self,
        kind: grana_scene::EnhanceKind,
        name: &str,
        source: usize,
        sigma: f32,
        cancel: &Cancel,
    ) -> Result<Intensity, ChannelsError> {
        if source >= self.channels() || !(sigma.is_finite() && sigma > 0.0) {
            return Err(ChannelsError::derived(Fault::EnhanceSigma {
                name: name.to_string(),
            }));
        }
        let info = self.level(0)?;
        let extent = info.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        grana_scene::enhancement_halo(sigma, info.spacing(), extent).ok_or_else(|| {
            ChannelsError::derived(Fault::EnhanceSigma {
                name: name.to_string(),
            })
        })?;
        let ranges = [0, 1, 2].map(|axis| {
            let window = limits[axis].min(TILE);
            let start = (limits[axis] - window) / 2;
            start..start + window
        });
        let spec = DerivedSpec::new(
            source,
            name.to_string(),
            [0.5; 3],
            Intensity::new(0.0, 1.0),
            Operation::Enhance(grana_scene::EnhanceSpec::new(kind, sigma)),
        );
        let warps = Warps::default();
        let reader = ChannelSource {
            channels: self,
            time: 0,
            level: 0,
            warps: &warps,
            cancel,
        };
        if cancel.cancelled() {
            return Err(ChannelsError::derived(Fault::Cancelled));
        }
        let data = operator::read(&spec, &reader, &ranges, info, self.pyramid.channels())?;
        let mut values = vec![0.0f32; data.voxel_count()];
        data.write_values(&mut values);
        let maximum = values
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .fold(0.0f32, f32::max);
        if !maximum.is_finite() || maximum <= 0.0 {
            return Ok(Intensity::new(0.0, 1.0));
        }
        Ok(Intensity::new(0.0, maximum))
    }

    pub fn linear_range(
        &self,
        terms: &[Term],
        offset: f32,
        cancel: &Cancel,
    ) -> Result<Intensity, ChannelsError> {
        let channels = self.channels();
        if terms.is_empty() {
            return Err(ChannelsError::derived(Fault::LinearEmpty));
        }
        if terms.iter().any(|term| term.channel() >= channels) {
            return Err(ChannelsError::derived(Fault::LinearChannels));
        }
        let info = self.level(0)?;
        let extent = info.extent();
        let limits = [extent.x(), extent.y(), extent.z()];
        let ranges = [0, 1, 2].map(|axis| {
            let window = limits[axis].min(TILE);
            let start = (limits[axis] - window) / 2;
            start..start + window
        });
        let count = Extent::new(
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        )
        .voxel_count() as usize;
        let mut values = vec![offset; count];
        let mut operand = vec![0.0f32; count];
        for term in terms {
            let no_data = self
                .pyramid
                .channels()
                .get(term.channel())
                .and_then(ChannelInfo::no_data);
            let data =
                self.read_region(0, 0, term.channel(), &ranges, &Warps::default(), cancel)?;
            data.write_values_absent_as_nan(no_data, &mut operand);
            for (value, operand) in values.iter_mut().zip(&operand) {
                *value = match operand.is_finite() {
                    true => *value + term.coefficient() * operand,
                    false => f32::NAN,
                };
            }
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for value in values.iter().copied().filter(|value| value.is_finite()) {
            min = min.min(value);
            max = max.max(value);
        }
        Ok(match min < max {
            true => Intensity::new(min, max),
            false => Intensity::new(0.0, 1.0),
        })
    }

    fn channels(&self) -> usize {
        self.stored_channels() + self.derived.len()
    }

    pub(crate) fn stored_channels(&self) -> usize {
        self.reader.pyramid().channel_count()
    }

    fn level(&self, level: usize) -> Result<Level, ChannelsError> {
        self.pyramid
            .levels()
            .get(level)
            .copied()
            .ok_or_else(|| ChannelsError::derived(Fault::DerivedLevel { level }))
    }

    pub fn read_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warps: &Warps,
        cancel: &Cancel,
    ) -> Result<VoxelData, ChannelsError> {
        let stored = self.stored_channels();
        if channel < stored {
            let warp = self.aligned(channel, warps);
            return self.read_stored(time, level, channel, ranges, &warp);
        }
        let node = self
            .derived
            .get(channel - stored)
            .ok_or_else(|| ChannelsError::derived(Fault::StoredChannels { stored, channel }))?;
        let info = self.level(level)?;
        let reader = ChannelSource {
            channels: self,
            time,
            level,
            warps,
            cancel,
        };
        match &node.kind {
            Kind::Mask(mask_channel) => {
                let data = reader.read(mask_channel.source(), ranges)?;
                let mask = mask_channel
                    .mask(time, info)
                    .map_err(ChannelsError::derived)?;
                Ok(masked(&data, ranges, &mask))
            }
            Kind::Restore(restore) => restore.region(
                &Site {
                    source: &reader,
                    time,
                    level,
                    info,
                    warps,
                },
                ranges,
                cancel,
            ),
            Kind::Operator => {
                operator::read(&node.spec, &reader, ranges, info, self.pyramid.channels())
            }
            Kind::Distance(distance) => {
                let source = self
                    .pyramid
                    .channels()
                    .get(distance.source())
                    .ok_or_else(|| {
                        ChannelsError::derived(Fault::OperatorReadsDataset {
                            name: node.spec.name().to_string(),
                        })
                    })?;
                distance.region(
                    &Site {
                        source: &reader,
                        time,
                        level,
                        info,
                        warps,
                    },
                    source,
                    ranges,
                    self.bound_stamp(),
                    cancel,
                )
            }
            Kind::Bleach { source, factors } => {
                let factors = factors
                    .as_ref()
                    .map_err(|fault| ChannelsError::derived(fault.clone()))?;
                let data = reader.read(*source, ranges)?;
                let factor = factors
                    .get(time as usize)
                    .copied()
                    .unwrap_or(1.0)
                    .clamp(1.0e-3, 1.0e3);
                Ok(scaled(&data, 1.0 / factor))
            }
            Kind::Plugin { pinned, params } => {
                let data = reader.read(node.spec.source(), ranges)?;
                let source = self
                    .pyramid
                    .channels()
                    .get(node.spec.source())
                    .ok_or_else(|| {
                        ChannelsError::derived(Fault::external(
                            "the plugin channel reads a channel outside the dataset".to_string(),
                        ))
                    })?;
                let count = ranges
                    .iter()
                    .map(|range| (range.end - range.start) as usize)
                    .product::<usize>();
                let mut values = vec![0.0f32; count];
                data.write_values_absent_as_nan(source.no_data(), &mut values);
                let runtime = grana_plugin_api::installed().ok_or_else(|| {
                    ChannelsError::derived(Fault::external(format!(
                        "the plugin {} channel {} needs the plugin runtime",
                        pinned.name(),
                        node.spec.name()
                    )))
                })?;
                let out = runtime.channel(pinned, &values, params).map_err(|error| {
                    ChannelsError::derived(Fault::external(format!(
                        "the plugin {} channel {} failed: {error}",
                        pinned.name(),
                        node.spec.name()
                    )))
                })?;
                if out.len() != values.len() {
                    return Err(ChannelsError::derived(Fault::external(format!(
                        "the plugin {} returned {} values for {} inputs",
                        pinned.name(),
                        out.len(),
                        values.len()
                    ))));
                }
                Ok(VoxelData::F32(out))
            }
        }
    }

    pub fn read_brick(
        &self,
        time: u32,
        level: usize,
        coord: BrickCoord,
        warps: &Warps,
        channels: ChannelSet,
        cancel: &Cancel,
    ) -> Result<BrickData, ChannelsError> {
        assert!(
            self.metric.is_none(),
            "a brick belongs to the source grid the renderer streams"
        );
        let stored = self.stored_channels();
        let placed = self.placed(warps);
        if !channels.covers(self.channels()) {
            return self.read_brick_scope(time, level, coord, warps, channels, cancel);
        }
        let data = self
            .reader
            .read_brick(time, level, coord, &placed)
            .map_err(ChannelsError::Image)?;
        if self.derived.is_empty() {
            return Ok(data);
        }
        let info = self.level(level)?;
        let grid = BrickGrid::new(info.extent());
        let mut channels = data.into_channels();
        for index in 0..self.derived.len() {
            let ranges = grid.padded_range(coord);
            let region = self.read_region(time, level, stored + index, &ranges, warps, cancel)?;
            let origin = [ranges[0].start, ranges[1].start, ranges[2].start];
            let covered = Extent::new(
                ranges[0].end - ranges[0].start,
                ranges[1].end - ranges[1].start,
                ranges[2].end - ranges[2].start,
            );
            channels.push(pad_brick(
                &region,
                origin,
                covered,
                grid.origin(coord),
                info.extent(),
            ));
        }
        Ok(BrickData::new(channels))
    }

    pub fn empty(
        &self,
        time: u32,
        level: usize,
        coord: BrickCoord,
        warps: &Warps,
    ) -> Result<Option<NoData>, ChannelsError> {
        assert!(
            self.metric.is_none(),
            "a brick belongs to the source grid the renderer streams"
        );
        let Some(fill) = self
            .reader
            .empty(time, level, coord, &self.placed(warps))
            .map_err(ChannelsError::Image)?
        else {
            return Ok(None);
        };
        let uniform = fill.value() == 0.0
            && self
                .derived
                .iter()
                .all(|node| matches!(node.kind, Kind::Mask(_) | Kind::Bleach { .. }));
        Ok(uniform.then_some(fill))
    }

    fn read_brick_scope(
        &self,
        time: u32,
        level: usize,
        coord: BrickCoord,
        warps: &Warps,
        channels: ChannelSet,
        cancel: &Cancel,
    ) -> Result<BrickData, ChannelsError> {
        let info = self.level(level)?;
        let grid = BrickGrid::new(info.extent());
        let ranges = grid.padded_range(coord);
        let origin = [ranges[0].start, ranges[1].start, ranges[2].start];
        let covered = Extent::new(
            ranges[0].end - ranges[0].start,
            ranges[1].end - ranges[1].start,
            ranges[2].end - ranges[2].start,
        );
        let formats = &self.reader.pyramid().channels();
        let bricks = (0..self.channels())
            .into_par_iter()
            .map(|channel| {
                if !channels.contains(channel) {
                    let no_data = formats.get(channel).map_or_else(
                        || grana_core::NoData::zero(grana_core::VoxelFormat::F32),
                        grana_core::ChannelInfo::fill,
                    );
                    return Ok(blank_brick(no_data));
                }
                let region = self.read_region(time, level, channel, &ranges, warps, cancel)?;
                Ok(pad_brick(
                    &region,
                    origin,
                    covered,
                    grid.origin(coord),
                    info.extent(),
                ))
            })
            .collect::<Result<Vec<_>, ChannelsError>>()?;
        Ok(BrickData::new(bricks))
    }

    pub fn stored_region(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warp: &Warp,
    ) -> Result<VoxelData, ChannelsError> {
        assert!(
            channel < self.stored_channels(),
            "a stored read names a stored channel"
        );
        self.read_stored(time, level, channel, ranges, warp)
    }

    fn placed(&self, warps: &Warps) -> Warps {
        Warps::new(
            (0..self.stored_channels())
                .map(|channel| self.aligned(channel, warps))
                .collect(),
        )
    }

    fn aligned(&self, channel: usize, warps: &Warps) -> Warp {
        warps.get(channel).added(self.registration.warp(channel))
    }

    fn read_stored(
        &self,
        time: u32,
        level: usize,
        channel: usize,
        ranges: &[Range<u32>; 3],
        warp: &Warp,
    ) -> Result<VoxelData, ChannelsError> {
        match &self.metric {
            Some(metric) => metric
                .read_region(&self.reader, time, level, channel, ranges, warp)
                .map_err(ChannelsError::Image),
            None => self
                .reader
                .read_region(time, level, channel, ranges, warp)
                .map_err(ChannelsError::Image),
        }
    }
}

impl Channels {
    fn derive(&self, scene: &Scene) -> Vec<Node> {
        scene
            .derived()
            .iter()
            .map(|entry| {
                let spec = entry.spec().clone();
                let kind = match spec.operation() {
                    Operation::Mask { .. } => Kind::Mask(
                        entry
                            .mask()
                            .expect("a bound mask channel carries its object frames")
                            .clone(),
                    ),
                    Operation::Restore(restore) => Kind::Restore(RestoreChannel::new(
                        spec.source(),
                        restore.psf().clone(),
                        restore.iterations(),
                        self.registration.digest(),
                    )),
                    Operation::Bleach => Kind::Bleach {
                        source: spec.source(),
                        factors: self
                            .bleach_factors(spec.source(), scene.drifts())
                            .map_err(Fault::from),
                    },
                    Operation::Smooth(_)
                    | Operation::Threshold(_)
                    | Operation::Median(_)
                    | Operation::Morphology(_)
                    | Operation::Enhance(_)
                    | Operation::Background(_)
                    | Operation::Ratio(_)
                    | Operation::Linear(_)
                    | Operation::Stain(_)
                    | Operation::Boolean(_)
                    | Operation::PixelClassifier(_) => Kind::Operator,
                    Operation::Distance(distance) => {
                        Kind::Distance(distance::DistanceChannel::new(
                            spec.name().to_string(),
                            spec.source(),
                            distance.max_distance(),
                            entry.mask().cloned(),
                        ))
                    }
                    Operation::Plugin(plugin) => Kind::Plugin {
                        pinned: plugin.pinned().clone(),
                        params: Arc::from(plugin.params()),
                    },
                };
                Node { spec, kind }
            })
            .collect()
    }

    fn bound_stamp(&self) -> u64 {
        let mut digest = grana_geometry::Digest::new();
        for node in &self.derived {
            match &node.kind {
                Kind::Mask(mask) => digest.mix(mask.stamp()),
                Kind::Distance(distance) => digest.mix(distance.stamp()),
                Kind::Restore(_) | Kind::Operator | Kind::Bleach { .. } | Kind::Plugin { .. } => {}
            }
        }
        digest.finish()
    }

    pub fn bleach_factors(
        &self,
        source: usize,
        drifts: &grana_scene::Drifts,
    ) -> Result<Arc<[f32]>, ChannelsError> {
        let stored = self.stored_channels();
        if source >= stored {
            return Err(ChannelsError::derived(Fault::BleachStored));
        }
        let frames = self.pyramid.frame_count();
        let level = self.bleach_level();
        let info = self.level(level)?;
        let extent = info.extent();
        let ranges = [0, 1, 2].map(|axis| {
            let limit = [extent.x(), extent.y(), extent.z()][axis];
            let span = limit.min(BLEACH_WINDOW).min(if axis == 2 {
                BLEACH_PLANES
            } else {
                BLEACH_WINDOW
            });
            let start = (limit - span) / 2;
            start..start + span
        });
        let sampled = frames.clamp(1, BLEACH_FRAMES);
        let mut levels = Vec::with_capacity(sampled as usize);
        for index in 0..sampled {
            let time = (index as u64 * u64::from(frames - 1)
                / u64::from(sampled.saturating_sub(1).max(1))) as u32;
            let data = self
                .reader
                .read_region(
                    time.min(frames - 1),
                    level,
                    source,
                    &ranges,
                    drifts.warp(source, time),
                )
                .map_err(ChannelsError::Image)?;
            let mut values = vec![0.0f32; data.voxel_count()];
            data.write_values(&mut values);
            values.retain(|value| value.is_finite());
            values.sort_unstable_by(f32::total_cmp);
            let bright = values
                .get((values.len().saturating_sub(1)) * BLEACH_PERCENTILE / 100)
                .copied()
                .unwrap_or(0.0);
            levels.push((bright > 0.0).then_some(bright));
        }
        let Some(reference) = levels.iter().flatten().next().copied() else {
            return Ok(vec![1.0; frames as usize].into());
        };
        let factors = (0..frames)
            .map(|time| {
                if frames <= 1 {
                    return 1.0;
                }
                let position = time as f32 * (sampled - 1) as f32 / (frames - 1) as f32;
                let low = (position.floor() as u32).min(sampled - 1) as usize;
                let high = (low + 1).min(sampled as usize - 1);
                let before = (0..=low)
                    .rev()
                    .find_map(|index| levels[index].map(|value| (index, value)));
                let after = (high..levels.len())
                    .find_map(|index| levels[index].map(|value| (index, value)));
                let bright = match (before, after) {
                    (Some((left, a)), Some((right, b))) if right > left => {
                        a + (b - a) * (position - left as f32) / (right - left) as f32
                    }
                    (Some((_, value)), _) => value,
                    (None, Some((_, value))) => value,
                    (None, None) => reference,
                };
                (bright / reference).clamp(1.0e-3, 1.0e3)
            })
            .collect::<Vec<_>>();
        Ok(factors.into())
    }

    pub fn bleach_range(
        &self,
        source: usize,
        drifts: &grana_scene::Drifts,
    ) -> Result<Intensity, ChannelsError> {
        let factors = self.bleach_factors(source, drifts)?;
        let low = factors.iter().copied().fold(f32::INFINITY, f32::min);
        let high = factors.iter().copied().fold(0.0f32, f32::max);
        let fundus = self.reader.pyramid().channels()[source].intensity();
        if !(low.is_finite() && high.is_finite() && low > 0.0 && high > 0.0) {
            return Ok(fundus);
        }
        let min = fundus.min() / high;
        let max = fundus.max() / low;
        if min.is_finite() && max.is_finite() && min < max {
            Ok(Intensity::new(min, max))
        } else {
            Ok(fundus)
        }
    }

    fn bleach_level(&self) -> usize {
        let mut level = 0;
        for index in 0..self.pyramid.level_count() {
            if self.pyramid.level(index).extent().max_dimension() >= BLEACH_WINDOW {
                level = index;
            }
        }
        level.min(self.pyramid.stored().saturating_sub(1))
    }
}

struct ChannelSource<'a> {
    channels: &'a Channels,
    time: u32,
    level: usize,
    warps: &'a Warps,
    cancel: &'a Cancel,
}

impl RegionSource for ChannelSource<'_> {
    fn read(&self, channel: usize, ranges: &[Range<u32>; 3]) -> Result<VoxelData, ChannelsError> {
        self.channels.read_region(
            self.time,
            self.level,
            channel,
            ranges,
            self.warps,
            self.cancel,
        )
    }
}

impl RestoreChannel {
    fn new(source: usize, psf: Psf, iterations: u32, registration: u64) -> Self {
        Self {
            source,
            psf,
            iterations,
            registration,
            banks: Mutex::new(HashMap::new()),
            tiles: Mutex::new(Vec::new()),
        }
    }

    fn warp_digest(&self, warps: &Warps) -> u64 {
        let mut digest = warps.digest();
        digest = digest.rotate_left(17) ^ self.registration;
        digest.wrapping_mul(0x0000_0100_0000_01b3)
    }

    fn bank(&self, site: &Site<'_>) -> Arc<KernelBank> {
        let key = site.level as u32;
        {
            let banks = self.banks.lock_or_reset(|banks| banks.clear());
            if let Some(bank) = banks.get(&key) {
                return Arc::clone(bank);
            }
        }
        let bank = Arc::new(self.psf.bank(site.info.spacing(), site.info.extent().z()));
        let mut banks = self.banks.lock_or_reset(|banks| banks.clear());
        if let Some(existing) = banks.get(&key) {
            return Arc::clone(existing);
        }
        banks.insert(key, Arc::clone(&bank));
        bank
    }

    fn region(
        &self,
        site: &Site<'_>,
        ranges: &[Range<u32>; 3],
        cancel: &Cancel,
    ) -> Result<VoxelData, ChannelsError> {
        let limits = {
            let extent = site.info.extent();
            [extent.x(), extent.y(), extent.z()]
        };
        if (0..3)
            .any(|axis| ranges[axis].start >= ranges[axis].end || ranges[axis].end > limits[axis])
        {
            return Err(ChannelsError::derived(Fault::RegionOutside));
        }
        let bank = self.bank(site);
        let dims = [0, 1, 2].map(|axis| ranges[axis].end - ranges[axis].start);
        let width = dims[0] as usize;
        let height = dims[1] as usize;
        let voxels = (width * height * dims[2] as usize).max(1);
        let mut sum = Sum {
            values: vec![0.0f32; voxels],
            weights: vec![0.0f32; voxels],
            ranges: ranges.clone(),
            width,
            height,
        };
        let halo = halo(bank.dims());
        let counts = [0, 1, 2].map(|axis| limits[axis].div_ceil(TILE));
        let first = [0, 1, 2].map(|axis| ranges[axis].start.saturating_sub(halo[axis]) / TILE);
        let last = [0, 1, 2].map(|axis| {
            let end = ranges[axis]
                .end
                .saturating_add(halo[axis])
                .min(limits[axis]);
            ((end - 1) / TILE).min(counts[axis] - 1)
        });
        let mut pending = Vec::with_capacity(TILE_BATCH);
        for tile_z in first[2]..=last[2] {
            for tile_y in first[1]..=last[1] {
                for tile_x in first[0]..=last[0] {
                    let coord = [tile_x, tile_y, tile_z];
                    match self.held(site, coord) {
                        Some(tile) => sum.add(&tile),
                        None => {
                            pending.push(self.plan(site, &bank, coord));
                            if pending.len() == TILE_BATCH {
                                self.flush(site, &bank, &mut pending, &mut sum, cancel)?;
                            }
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            self.flush(site, &bank, &mut pending, &mut sum, cancel)?;
        }
        for (value, weight) in sum.values.iter_mut().zip(&sum.weights) {
            assert!(*weight > 0.0, "every restored voxel lies under a tile");
            *value /= *weight;
        }
        Ok(VoxelData::F32(sum.values))
    }

    fn held(&self, site: &Site<'_>, coord: [u32; 3]) -> Option<Arc<RestoredTile>> {
        let key = (
            site.time,
            site.level as u32,
            self.warp_digest(site.warps),
            coord,
        );
        let mut tiles = self.tiles.lock_or_reset(|tiles| tiles.clear());
        let index = tiles.iter().position(|tile| tile.key == key)?;
        let tile = Arc::clone(&tiles[index]);
        tiles.remove(index);
        tiles.push(Arc::clone(&tile));
        Some(tile)
    }

    fn plan(&self, site: &Site<'_>, bank: &KernelBank, coord: [u32; 3]) -> TilePlan {
        let limits = {
            let extent = site.info.extent();
            [extent.x(), extent.y(), extent.z()]
        };
        let core = [0, 1, 2].map(|axis| {
            let start = coord[axis] * TILE;
            start..start.saturating_add(TILE).min(limits[axis])
        });
        assert!(
            core.iter().all(|range| range.start < range.end),
            "a restored tile lies inside the volume"
        );
        let halo = halo(bank.dims());
        let growth = self.iterations.min(HALO_GROWTH_LIMIT);
        let ranges = expand(&core, &halo, &limits);
        let probe = expand(&ranges, &[0, 1, 2].map(|axis| halo[axis] + growth), &limits);
        TilePlan {
            key: (
                site.time,
                site.level as u32,
                self.warp_digest(site.warps),
                coord,
            ),
            core,
            ranges,
            probe,
        }
    }

    fn flush(
        &self,
        site: &Site<'_>,
        bank: &KernelBank,
        pending: &mut Vec<TilePlan>,
        sum: &mut Sum,
        cancel: &Cancel,
    ) -> Result<(), ChannelsError> {
        let plans = std::mem::take(pending);
        let mut sources = Vec::with_capacity(plans.len());
        for plan in &plans {
            let extent = extent_of(&plan.probe);
            let data = site.source.read(self.source, &plan.probe)?;
            let mut values = vec![0.0f32; extent.voxel_count() as usize];
            data.write_values(&mut values);
            sources.push(values);
        }
        let jobs = plans
            .iter()
            .zip(&sources)
            .map(|(plan, source)| RestoreJob {
                dims: [
                    plan.probe[0].end - plan.probe[0].start,
                    plan.probe[1].end - plan.probe[1].start,
                    plan.probe[2].end - plan.probe[2].start,
                ],
                source,
                first_plane: plan.probe[2].start,
                iterations: self.iterations,
            })
            .collect::<Vec<_>>();
        let restorer =
            Restorer::shared().map_err(|detail| ChannelsError::derived(Fault::external(detail)))?;
        let restored = match restorer.restore_batch(bank, &jobs, cancel) {
            Ok(restored) => restored,
            Err(_) if cancel.cancelled() => {
                return Err(ChannelsError::derived(Fault::Cancelled));
            }
            Err(detail) => {
                return Err(ChannelsError::derived(Fault::external(detail)));
            }
        };
        let mut built: Vec<Arc<RestoredTile>> = Vec::with_capacity(plans.len());
        for (plan, values) in plans.iter().zip(&restored) {
            let covered = extent_of(&plan.ranges);
            let mut tile_values = vec![0.0f32; covered.voxel_count() as usize];
            copy(
                &mut Target {
                    values: &mut tile_values,
                    extent: covered,
                    ranges: plan.ranges.clone(),
                },
                &Source {
                    values,
                    extent: extent_of(&plan.probe),
                    ranges: plan.probe.clone(),
                },
                &plan.ranges,
            );
            built.push(Arc::new(RestoredTile {
                key: plan.key,
                core: plan.core.clone(),
                ranges: plan.ranges.clone(),
                values: tile_values,
            }));
        }
        for tile in &built {
            sum.add(tile);
        }
        let mut tiles = self.tiles.lock_or_reset(|tiles| tiles.clear());
        for tile in built {
            tiles.push(tile);
            if tiles.len() > TILE_LIMIT {
                tiles.remove(0);
            }
        }
        Ok(())
    }
}

struct TilePlan {
    key: (u32, u32, u64, [u32; 3]),
    core: [Range<u32>; 3],
    ranges: [Range<u32>; 3],
    probe: [Range<u32>; 3],
}

struct Sum {
    values: Vec<f32>,
    weights: Vec<f32>,
    ranges: [Range<u32>; 3],
    width: usize,
    height: usize,
}

impl Sum {
    fn add(&mut self, tile: &RestoredTile) {
        let overlap = intersection(&self.ranges, &tile.ranges);
        if overlap.iter().any(|range| range.start >= range.end) {
            return;
        }
        let axis = [0, 1, 2].map(|axis| {
            overlap[axis]
                .clone()
                .map(|position| tile.axis_weight(axis, position))
                .collect::<Vec<f32>>()
        });
        let tile_width = (tile.ranges[0].end - tile.ranges[0].start) as usize;
        let tile_height = (tile.ranges[1].end - tile.ranges[1].start) as usize;
        for z in overlap[2].clone() {
            for y in overlap[1].clone() {
                for x in overlap[0].clone() {
                    let weight = axis[0][(x - overlap[0].start) as usize]
                        * axis[1][(y - overlap[1].start) as usize]
                        * axis[2][(z - overlap[2].start) as usize];
                    let target = (x - self.ranges[0].start) as usize
                        + self.width
                            * ((y - self.ranges[1].start) as usize
                                + self.height * (z - self.ranges[2].start) as usize);
                    let source = (x - tile.ranges[0].start) as usize
                        + tile_width
                            * ((y - tile.ranges[1].start) as usize
                                + tile_height * (z - tile.ranges[2].start) as usize);
                    self.values[target] += weight * tile.values[source];
                    self.weights[target] += weight;
                }
            }
        }
    }
}

fn scaled(data: &VoxelData, factor: f32) -> VoxelData {
    let mut values = vec![0.0f32; data.voxel_count()];
    data.write_values(&mut values);
    for value in &mut values {
        *value *= factor;
    }
    VoxelData::F32(values)
}

fn halo(dims: [u32; 3]) -> [u32; 3] {
    [dims[0] / 2, dims[1] / 2, dims[2] / 2]
}

fn expand(ranges: &[Range<u32>; 3], by: &[u32; 3], limits: &[u32; 3]) -> [Range<u32>; 3] {
    [0, 1, 2].map(|axis| {
        ranges[axis].start.saturating_sub(by[axis])
            ..ranges[axis].end.saturating_add(by[axis]).min(limits[axis])
    })
}

fn extent_of(ranges: &[Range<u32>; 3]) -> Extent {
    Extent::new(
        ranges[0].end - ranges[0].start,
        ranges[1].end - ranges[1].start,
        ranges[2].end - ranges[2].start,
    )
}

fn intersection(left: &[Range<u32>; 3], right: &[Range<u32>; 3]) -> [Range<u32>; 3] {
    [0, 1, 2]
        .map(|axis| left[axis].start.max(right[axis].start)..left[axis].end.min(right[axis].end))
}

struct Target<'a> {
    values: &'a mut [f32],
    extent: Extent,
    ranges: [Range<u32>; 3],
}

struct Source<'a> {
    values: &'a [f32],
    extent: Extent,
    ranges: [Range<u32>; 3],
}

fn copy(target: &mut Target<'_>, source: &Source<'_>, overlap: &[Range<u32>; 3]) {
    let width = (overlap[0].end - overlap[0].start) as usize;
    for z in overlap[2].clone() {
        for y in overlap[1].clone() {
            let source_start = source.extent.index(
                overlap[0].start - source.ranges[0].start,
                y - source.ranges[1].start,
                z - source.ranges[2].start,
            ) as usize;
            let target_start = target.extent.index(
                overlap[0].start - target.ranges[0].start,
                y - target.ranges[1].start,
                z - target.ranges[2].start,
            ) as usize;
            target.values[target_start..target_start + width]
                .copy_from_slice(&source.values[source_start..source_start + width]);
        }
    }
}

pub fn masked(data: &VoxelData, ranges: &[Range<u32>; 3], mask: &Mask) -> VoxelData {
    let width = (ranges[0].end - ranges[0].start).max(1);
    let height = (ranges[1].end - ranges[1].start).max(1);
    let depth = (ranges[2].end - ranges[2].start).max(1);
    macro_rules! mask {
        ($($variant:ident),*) => {
            match data {
                $(
                    VoxelData::$variant(values) => VoxelData::$variant(mask_values(
                        values, ranges, width, height, depth, mask,
                    )),
                )*
            }
        };
    }
    mask!(U8, U16, U32, U64, I8, I16, I32, I64, F32, F64)
}

fn mask_values<T: Copy + Default>(
    values: &[T],
    ranges: &[Range<u32>; 3],
    width: u32,
    height: u32,
    depth: u32,
    mask: &Mask,
) -> Vec<T> {
    assert_eq!(
        values.len(),
        width as usize * height as usize * depth as usize,
        "the masked channel covers every voxel of the request"
    );
    let mut masked = values.to_vec();
    let mut index = 0;
    for z in 0..depth {
        for y in 0..height {
            for x in 0..width {
                let cell = [
                    ranges[0].start + x,
                    ranges[1].start + y,
                    ranges[2].start + z,
                ];
                if !mask.contains_cell(cell) {
                    masked[index] = T::default();
                }
                index += 1;
            }
        }
    }
    masked
}
