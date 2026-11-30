use std::sync::{Arc, Mutex};

use grana_object::{Mask, rasterize};
use grana_optics::Psf;
use grana_volume::{
    ChannelInfo, Intensity, Level, NoData, Statistics, Stretch, VoxelFormat, VoxelSemantics,
};

use crate::mask::MaskGate;
use crate::object_set::ObjectSetId;

const CACHE_LIMIT: usize = 4;
const INTENSITY_FLOOR: f32 = 0.0;

pub const GAUSSIAN_REACH: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmoothSpec {
    sigma: f32,
}

impl SmoothSpec {
    pub fn new(sigma: f32) -> Self {
        assert!(
            sigma.is_finite() && sigma > 0.0,
            "a smoothing operator blurs by a positive distance"
        );
        Self { sigma }
    }

    pub fn sigma(self) -> f32 {
        self.sigma
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackgroundSpec {
    radius: f32,
}

impl BackgroundSpec {
    pub fn new(radius: f32) -> Self {
        assert!(
            radius.is_finite() && radius > 0.0,
            "a background operator measures a positive radius"
        );
        Self { radius }
    }

    pub fn radius(self) -> f32 {
        self.radius
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RatioSpec {
    denominator: usize,
}

impl RatioSpec {
    pub fn new(denominator: usize) -> Self {
        Self { denominator }
    }

    pub fn denominator(self) -> usize {
        self.denominator
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RestoreSpec {
    psf: Psf,
    iterations: u32,
}

impl RestoreSpec {
    pub fn new(psf: Psf, iterations: u32) -> Self {
        assert!(
            (1..=1000).contains(&iterations),
            "richardson-lucy runs a bounded number of iterations"
        );
        Self { psf, iterations }
    }

    pub fn psf(&self) -> &Psf {
        &self.psf
    }

    pub fn iterations(&self) -> u32 {
        self.iterations
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    Mask { set: ObjectSetId },
    Restore(RestoreSpec),
    Smooth(SmoothSpec),
    Background(BackgroundSpec),
    Ratio(RatioSpec),
    Bleach,
}

impl Operation {
    pub fn mask(&self) -> Option<ObjectSetId> {
        match self {
            Self::Mask { set } => Some(*set),
            Self::Restore(_)
            | Self::Smooth(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach => None,
        }
    }

    pub fn restore(&self) -> Option<&RestoreSpec> {
        match self {
            Self::Restore(spec) => Some(spec),
            Self::Mask { .. }
            | Self::Smooth(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach => None,
        }
    }

    pub fn smooth(&self) -> Option<f32> {
        match self {
            Self::Smooth(spec) => Some(spec.sigma()),
            _ => None,
        }
    }

    pub fn background(&self) -> Option<f32> {
        match self {
            Self::Background(spec) => Some(spec.radius()),
            _ => None,
        }
    }

    pub fn ratio(&self) -> Option<usize> {
        match self {
            Self::Ratio(spec) => Some(spec.denominator()),
            _ => None,
        }
    }

    pub fn bleach(&self) -> bool {
        matches!(self, Self::Bleach)
    }

    pub fn spread(&self) -> Option<f32> {
        match self {
            Self::Smooth(smooth) => Some(GAUSSIAN_REACH * smooth.sigma()),
            Self::Background(background) => Some(background.radius()),
            Self::Mask { .. } | Self::Ratio(_) | Self::Bleach => Some(0.0),
            Self::Restore(_) => None,
        }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let length = stretch.mean_length();
        match self {
            Self::Smooth(spec) => Self::Smooth(SmoothSpec::new(spec.sigma() * length)),
            Self::Background(spec) => Self::Background(BackgroundSpec::new(spec.radius() * length)),
            Self::Mask { set } => Self::Mask { set },
            Self::Restore(spec) => Self::Restore(spec),
            Self::Ratio(spec) => Self::Ratio(spec),
            Self::Bleach => Self::Bleach,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DerivedSpec {
    name: String,
    tint: [f32; 3],
    intensity: Intensity,
    source: usize,
    operation: Operation,
}

impl DerivedSpec {
    pub fn new(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        operation: Operation,
    ) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "a derived channel carries a name for its display"
        );
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        assert!(
            intensity.span() > 0.0,
            "a derived channel declares a positive intensity span"
        );
        Self {
            name,
            tint,
            intensity,
            source,
            operation,
        }
    }

    pub fn masked(
        set: ObjectSetId,
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
    ) -> Self {
        Self::new(source, name, tint, intensity, Operation::Mask { set })
    }

    pub fn restored(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        psf: Psf,
        iterations: u32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Restore(RestoreSpec::new(psf, iterations)),
        )
    }

    pub fn smoothed(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        sigma: f32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Smooth(SmoothSpec::new(sigma)),
        )
    }

    pub fn background_subtracted(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        radius: f32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Background(BackgroundSpec::new(radius)),
        )
    }

    pub fn ratio(
        numerator: usize,
        denominator: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
    ) -> Self {
        assert_ne!(
            numerator, denominator,
            "a ratio channel divides two distinct channels"
        );
        Self::new(
            numerator,
            name,
            tint,
            intensity,
            Operation::Ratio(RatioSpec::new(denominator)),
        )
    }

    pub fn bleached(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
    ) -> Self {
        Self::new(source, name, tint, intensity, Operation::Bleach)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub fn intensity(&self) -> Intensity {
        self.intensity
    }

    pub fn source(&self) -> usize {
        self.source
    }

    pub fn operation(&self) -> &Operation {
        &self.operation
    }

    pub fn replacing(&self, operation: Operation, intensity: Intensity) -> Self {
        Self::new(
            self.source,
            self.name.clone(),
            self.tint,
            intensity,
            operation,
        )
    }

    pub fn rebased(&self, source: usize, denominator: Option<usize>) -> Self {
        let operation = match self.operation {
            Operation::Ratio(_) => Operation::Ratio(RatioSpec::new(
                denominator.expect("a ratio channel keeps its denominator"),
            )),
            Operation::Mask { .. }
            | Operation::Restore(_)
            | Operation::Smooth(_)
            | Operation::Background(_)
            | Operation::Bleach => self.operation.clone(),
        };
        Self {
            name: self.name.clone(),
            tint: self.tint,
            intensity: self.intensity,
            source,
            operation,
        }
    }

    pub fn mask(&self) -> Option<ObjectSetId> {
        self.operation.mask()
    }

    pub fn restore(&self) -> Option<&RestoreSpec> {
        self.operation.restore()
    }

    pub fn smooth(&self) -> Option<f32> {
        self.operation.smooth()
    }

    pub fn background(&self) -> Option<f32> {
        self.operation.background()
    }

    pub fn ratio_denominator(&self) -> Option<usize> {
        self.operation.ratio()
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self {
            name: self.name.clone(),
            tint: self.tint,
            intensity: self.intensity,
            source: self.source,
            operation: self.operation.clone().scaled(stretch),
        }
    }

    pub fn info(&self, source: &ChannelInfo) -> ChannelInfo {
        let format = if self.mask().is_some() {
            source.format()
        } else {
            VoxelFormat::F32
        };
        let semantics = if self.operation.mask().is_some() {
            VoxelSemantics::Presence
        } else {
            VoxelSemantics::Scalar
        };
        let info = ChannelInfo::new(
            self.name.clone(),
            self.tint,
            Statistics::declared(self.intensity, semantics),
            format,
        );
        match self.operation {
            Operation::Smooth(_) | Operation::Background(_) | Operation::Ratio(_) => {
                info.with_no_data(NoData::F32(f32::NAN))
            }
            Operation::Mask { .. } | Operation::Restore(_) | Operation::Bleach => info,
        }
    }
}

pub struct Derived {
    spec: Arc<DerivedSpec>,
    mask: Option<Arc<MaskChannel>>,
}

impl Derived {
    pub fn plain(spec: DerivedSpec) -> Self {
        assert!(
            spec.mask().is_none(),
            "a plain derived channel does not bind object frames"
        );
        Self {
            spec: Arc::new(spec),
            mask: None,
        }
    }

    pub fn masked(spec: DerivedSpec, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> Self {
        assert!(
            spec.mask().is_some(),
            "a bound mask channel masks an object set"
        );
        let channel = Arc::new(MaskChannel::new(spec.source(), gate, radius, stamp));
        Self {
            spec: Arc::new(spec),
            mask: Some(channel),
        }
    }

    pub fn spec(&self) -> &DerivedSpec {
        &self.spec
    }

    pub fn shared(&self) -> Arc<DerivedSpec> {
        Arc::clone(&self.spec)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self {
            spec: Arc::new(self.spec.scaled(stretch)),
            mask: self.mask.clone(),
        }
    }

    pub fn mask(&self) -> Option<&Arc<MaskChannel>> {
        self.mask.as_ref()
    }

    pub(crate) fn rebase(&mut self, source: usize, denominator: Option<usize>) {
        let spec = self.spec.rebased(source, denominator);
        if let Some(mask) = self.mask.as_ref() {
            let channel = MaskChannel::new(spec.source(), mask.gate(), mask.radius(), mask.stamp());
            self.mask = Some(Arc::new(channel));
        }
        self.spec = Arc::new(spec);
    }
}

pub fn derived_infos(
    specs: &[DerivedSpec],
    base: &[ChannelInfo],
) -> Result<Vec<ChannelInfo>, String> {
    let mut channels = base.to_vec();
    let mut infos = Vec::with_capacity(specs.len());
    for spec in specs {
        let source = channels.get(spec.source()).ok_or_else(|| {
            format!(
                "the derived channel {} reads a channel the dataset does not hold",
                spec.name()
            )
        })?;
        if let Some(denominator) = spec.ratio_denominator()
            && denominator >= channels.len()
        {
            return Err(format!(
                "the ratio channel {} divides a channel the dataset does not hold",
                spec.name()
            ));
        }
        let info = spec.info(source);
        channels.push(info.clone());
        infos.push(info);
    }
    Ok(infos)
}

pub fn mask_info(name: &str, tint: [f32; 3], source: &ChannelInfo) -> ChannelInfo {
    let intensity = mask_intensity(source);
    ChannelInfo::new(
        name.to_string(),
        tint,
        Statistics::declared(intensity, VoxelSemantics::Presence),
        source.format(),
    )
}

pub fn mask_intensity(source: &ChannelInfo) -> Intensity {
    let intensity = source.intensity();
    Intensity::new(
        intensity.min().min(INTENSITY_FLOOR),
        intensity.max().max(INTENSITY_FLOOR),
    )
}

struct CacheEntry {
    stamp: u64,
    time: u32,
    level: Level,
    mask: Arc<Mask>,
}

struct Bound {
    gate: Arc<MaskGate>,
    radius: f32,
    stamp: u64,
}

pub struct MaskChannel {
    source: usize,
    bound: Mutex<Bound>,
    cache: Mutex<Vec<CacheEntry>>,
}

impl MaskChannel {
    pub fn new(source: usize, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> Self {
        Self {
            source,
            bound: Mutex::new(Bound {
                gate,
                radius,
                stamp,
            }),
            cache: Mutex::new(Vec::new()),
        }
    }

    pub fn source(&self) -> usize {
        self.source
    }

    pub fn gate(&self) -> Arc<MaskGate> {
        let bound = self.bound.lock().unwrap_or_else(|error| error.into_inner());
        Arc::clone(&bound.gate)
    }

    pub fn radius(&self) -> f32 {
        self.bound
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .radius
    }

    pub fn stamp(&self) -> u64 {
        self.bound
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .stamp
    }

    pub fn refresh(&self, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> bool {
        let mut held = self.bound.lock().unwrap_or_else(|error| error.into_inner());
        if held.stamp == stamp {
            return false;
        }
        held.gate = gate;
        held.radius = radius;
        held.stamp = stamp;
        true
    }

    pub fn mask(&self, time: u32, level: Level) -> Result<Arc<Mask>, String> {
        let (gate, radius, stamp) = {
            let held = self.bound.lock().unwrap_or_else(|error| error.into_inner());
            (Arc::clone(&held.gate), held.radius, held.stamp)
        };
        {
            let cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(entry) = cache
                .iter()
                .find(|entry| entry.stamp == stamp && entry.time == time && entry.level == level)
            {
                return Ok(Arc::clone(&entry.mask));
            }
        }
        let Some(shape) = gate.shape(time)? else {
            return Ok(Arc::new(Mask::empty(level)));
        };
        let mask = Arc::new(rasterize(&shape, level, radius)?);
        let mut cache = self.cache.lock().unwrap_or_else(|error| error.into_inner());
        cache.retain(|entry| entry.stamp == stamp && entry.time != time);
        cache.push(CacheEntry {
            stamp,
            time,
            level,
            mask: Arc::clone(&mask),
        });
        if cache.len() > CACHE_LIMIT {
            cache.remove(0);
        }
        Ok(mask)
    }
}
