use std::sync::Arc;

use grana_sync::{Mutex, MutexGuard};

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Term {
    channel: usize,
    coefficient: f32,
}

impl Term {
    pub fn new(channel: usize, coefficient: f32) -> Self {
        assert!(
            coefficient.is_finite(),
            "a linear term scales its channel by a finite coefficient"
        );
        Self {
            channel,
            coefficient,
        }
    }

    pub fn channel(self) -> usize {
        self.channel
    }

    pub fn coefficient(self) -> f32 {
        self.coefficient
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearSpec {
    terms: Vec<Term>,
    offset: f32,
}

impl LinearSpec {
    pub fn new(terms: Vec<Term>, offset: f32) -> Self {
        assert!(
            offset.is_finite(),
            "a linear combination offsets its sum by a finite value"
        );
        assert!(
            !terms.is_empty(),
            "a linear combination sums the channels it names"
        );
        assert!(
            !linear_is_identity(&terms, offset),
            "a linear combination is not the identity of one channel"
        );
        Self { terms, offset }
    }

    pub fn terms(&self) -> &[Term] {
        &self.terms
    }

    pub fn offset(&self) -> f32 {
        self.offset
    }
}

pub fn linear_is_identity(terms: &[Term], offset: f32) -> bool {
    terms.len() == 1 && offset == 0.0 && terms[0].coefficient() == 1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BooleanOperator {
    And,
    Or,
}

impl BooleanOperator {
    pub fn code(self) -> u8 {
        match self {
            Self::And => 0,
            Self::Or => 1,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::And),
            1 => Some(Self::Or),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BooleanSpec {
    operator: BooleanOperator,
    channels: Vec<usize>,
}

impl BooleanSpec {
    pub fn new(operator: BooleanOperator, channels: Vec<usize>) -> Self {
        assert!(
            channels.len() >= 2,
            "a boolean combination combines two channels"
        );
        Self { operator, channels }
    }

    pub fn operator(&self) -> BooleanOperator {
        self.operator
    }

    pub fn channels(&self) -> &[usize] {
        &self.channels
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginSpec {
    pinned: grana_plugin_api::Pinned,
    params: Vec<f32>,
}

impl PluginSpec {
    pub fn new(pinned: grana_plugin_api::Pinned, params: Vec<f32>) -> Self {
        assert!(
            params.iter().all(|value| value.is_finite()),
            "a plugin channel carries finite parameters"
        );
        Self { pinned, params }
    }

    pub fn pinned(&self) -> &grana_plugin_api::Pinned {
        &self.pinned
    }

    pub fn params(&self) -> &[f32] {
        &self.params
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
    Linear(LinearSpec),
    Boolean(BooleanSpec),
    Plugin(PluginSpec),
}

impl Operation {
    pub fn mask(&self) -> Option<ObjectSetId> {
        match self {
            Self::Mask { set } => Some(*set),
            Self::Restore(_)
            | Self::Smooth(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Boolean(_)
            | Self::Plugin(_) => None,
        }
    }

    pub fn restore(&self) -> Option<&RestoreSpec> {
        match self {
            Self::Restore(spec) => Some(spec),
            Self::Mask { .. }
            | Self::Smooth(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Boolean(_)
            | Self::Plugin(_) => None,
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

    pub fn linear(&self) -> Option<&LinearSpec> {
        match self {
            Self::Linear(spec) => Some(spec),
            _ => None,
        }
    }

    pub fn boolean(&self) -> Option<&BooleanSpec> {
        match self {
            Self::Boolean(spec) => Some(spec),
            _ => None,
        }
    }

    pub fn plugin(&self) -> Option<&PluginSpec> {
        match self {
            Self::Plugin(spec) => Some(spec),
            _ => None,
        }
    }

    pub fn operands(&self) -> Vec<usize> {
        match self {
            Self::Ratio(spec) => vec![spec.denominator()],
            Self::Linear(spec) => spec.terms().iter().map(|term| term.channel()).collect(),
            Self::Boolean(spec) => spec.channels().to_vec(),
            Self::Mask { .. }
            | Self::Restore(_)
            | Self::Smooth(_)
            | Self::Background(_)
            | Self::Bleach
            | Self::Plugin(_) => Vec::new(),
        }
    }

    pub fn bleach(&self) -> bool {
        matches!(self, Self::Bleach)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let length = stretch.scalar().unwrap_or(1.0);
        match self {
            Self::Smooth(spec) => Self::Smooth(SmoothSpec::new(spec.sigma() * length)),
            Self::Background(spec) => Self::Background(BackgroundSpec::new(spec.radius() * length)),
            Self::Mask { .. }
            | Self::Restore(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Boolean(_)
            | Self::Plugin(_) => self.clone(),
        }
    }

    pub fn spread(&self) -> Option<f32> {
        match self {
            Self::Smooth(smooth) => Some(GAUSSIAN_REACH * smooth.sigma()),
            Self::Background(background) => Some(background.radius()),
            Self::Mask { .. }
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Boolean(_)
            | Self::Plugin(_) => Some(0.0),
            Self::Restore(_) => None,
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

    pub fn linear(
        terms: Vec<Term>,
        offset: f32,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
    ) -> Self {
        let source = terms
            .first()
            .copied()
            .expect("a linear combination sums the channels it names")
            .channel();
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Linear(LinearSpec::new(terms, offset)),
        )
    }

    pub fn processed(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        pinned: grana_plugin_api::Pinned,
        params: Vec<f32>,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Plugin(PluginSpec::new(pinned, params)),
        )
    }

    pub fn boolean(
        operator: BooleanOperator,
        channels: Vec<usize>,
        name: impl Into<String>,
        tint: [f32; 3],
    ) -> Self {
        let source = channels
            .first()
            .copied()
            .expect("a boolean combination combines the channels it names");
        Self::new(
            source,
            name,
            tint,
            presence_intensity(),
            Operation::Boolean(BooleanSpec::new(operator, channels)),
        )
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

    pub(crate) fn replacing(&self, operation: Operation, intensity: Intensity) -> Self {
        let source = match &operation {
            Operation::Linear(spec) => spec
                .terms()
                .first()
                .copied()
                .expect("a linear combination carries the channels it sums")
                .channel(),
            Operation::Boolean(spec) => spec
                .channels()
                .first()
                .copied()
                .expect("a boolean combination carries the channels it combines"),
            _ => self.source,
        };
        Self::new(source, self.name.clone(), self.tint, intensity, operation)
    }

    pub fn rebased(&self, removed: usize) -> Option<Self> {
        let operation = match &self.operation {
            Operation::Ratio(spec) => {
                Operation::Ratio(RatioSpec::new(rebased(spec.denominator(), removed)?))
            }
            Operation::Linear(spec) => Operation::Linear(LinearSpec::new(
                spec.terms()
                    .iter()
                    .map(|term| {
                        rebased(term.channel(), removed)
                            .map(|channel| Term::new(channel, term.coefficient()))
                    })
                    .collect::<Option<Vec<Term>>>()?,
                spec.offset(),
            )),
            Operation::Boolean(spec) => Operation::Boolean(BooleanSpec::new(
                spec.operator(),
                spec.channels()
                    .iter()
                    .map(|channel| rebased(*channel, removed))
                    .collect::<Option<Vec<usize>>>()?,
            )),
            Operation::Mask { .. }
            | Operation::Restore(_)
            | Operation::Smooth(_)
            | Operation::Background(_)
            | Operation::Bleach
            | Operation::Plugin(_) => self.operation.clone(),
        };
        Some(Self {
            name: self.name.clone(),
            tint: self.tint,
            intensity: self.intensity,
            source: rebased(self.source, removed)?,
            operation,
        })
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

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self {
            name: self.name.clone(),
            tint: self.tint,
            intensity: self.intensity,
            source: self.source,
            operation: self.operation.scaled(stretch),
        }
    }

    pub(crate) fn ratio_denominator(&self) -> Option<usize> {
        self.operation.ratio()
    }

    pub fn reads(&self, channel: usize) -> bool {
        self.source == channel || self.operation.operands().contains(&channel)
    }

    pub fn info(&self, source: &ChannelInfo) -> ChannelInfo {
        match self.operation {
            Operation::Mask { .. } => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Presence),
                source.format(),
            ),
            Operation::Boolean(_) => presence_info(&self.name, self.tint),
            Operation::Restore(_) | Operation::Bleach => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                VoxelFormat::F32,
            )
            .with_illumination(source.illumination()),
            Operation::Smooth(_) | Operation::Background(_) | Operation::Plugin(_) => {
                ChannelInfo::new(
                    self.name.clone(),
                    self.tint,
                    Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                    VoxelFormat::F32,
                )
                .with_no_data(NoData::F32(f32::NAN))
                .with_illumination(source.illumination())
            }
            Operation::Ratio(_) | Operation::Linear(_) => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                VoxelFormat::F32,
            )
            .with_no_data(NoData::F32(f32::NAN)),
        }
    }
}

fn presence_intensity() -> Intensity {
    Intensity::new(0.0, 1.0)
}

fn rebased(channel: usize, removed: usize) -> Option<usize> {
    match channel.cmp(&removed) {
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some(channel - 1),
        std::cmp::Ordering::Less => Some(channel),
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

    pub(crate) fn masked(spec: DerivedSpec, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> Self {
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

    pub(crate) fn rebase(&mut self, removed: usize) {
        let spec = self
            .spec
            .rebased(removed)
            .expect("a surviving derived channel reads channels the scene keeps");
        if *self.spec == spec {
            return;
        }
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
) -> Result<Vec<ChannelInfo>, grana_i18n::Fault> {
    let mut channels = base.to_vec();
    let mut infos = Vec::with_capacity(specs.len());
    for spec in specs {
        let source =
            channels
                .get(spec.source())
                .ok_or_else(|| grana_i18n::Fault::DerivedReadsMissing {
                    name: spec.name().to_string(),
                })?;
        if let Some(operand) = spec
            .operation()
            .operands()
            .into_iter()
            .find(|operand| *operand >= channels.len())
        {
            return Err(grana_i18n::Fault::DerivedOperandMissing {
                name: spec.name().to_string(),
                operand,
            });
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

pub fn presence_info(name: &str, tint: [f32; 3]) -> ChannelInfo {
    ChannelInfo::new(
        name.to_string(),
        tint,
        Statistics::declared(presence_intensity(), VoxelSemantics::Presence),
        VoxelFormat::F32,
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
    pub(crate) fn new(source: usize, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> Self {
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

    fn bound(&self) -> MutexGuard<'_, Bound> {
        self.bound.lock_or_reset(|bound| {
            bound.stamp = bound.stamp.wrapping_add(1);
            grana_log::alert!("the mask binding lock was poisoned; the binding is refreshed");
        })
    }

    pub(crate) fn gate(&self) -> Arc<MaskGate> {
        Arc::clone(&self.bound().gate)
    }

    pub fn radius(&self) -> f32 {
        self.bound().radius
    }

    pub fn stamp(&self) -> u64 {
        self.bound().stamp
    }

    pub(crate) fn refresh(&self, gate: Arc<MaskGate>, radius: f32, stamp: u64) -> bool {
        let mut held = self.bound();
        if held.stamp == stamp {
            return false;
        }
        *held = Bound {
            gate,
            radius,
            stamp,
        };
        true
    }

    pub fn mask(&self, time: u32, level: Level) -> Result<Arc<Mask>, grana_i18n::Fault> {
        let (gate, radius, stamp) = {
            let held = self
                .bound
                .lock()
                .map_err(|_| grana_i18n::Fault::InternalFault {
                    subject: "the mask channel".to_string(),
                    detail: "the mask binding lock was poisoned".to_string(),
                })?;
            (Arc::clone(&held.gate), held.radius, held.stamp)
        };
        {
            let cache = self.cache.lock_or_reset(|cache| cache.clear());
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
        let mut cache = self.cache.lock_or_reset(|cache| cache.clear());
        cache.retain(|entry| entry.stamp == stamp);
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
