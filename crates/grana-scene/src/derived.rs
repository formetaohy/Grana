use std::sync::Arc;

use grana_base::sync::{Mutex, MutexGuard};

use grana_core::{
    ChannelInfo, Extent, Intensity, Level, NoData, Spacing, Statistics, Stretch, VoxelFormat,
    VoxelSemantics,
};
use grana_object::{Mask, rasterize};
use grana_optics::Psf;

use crate::mask::MaskGate;
use crate::object_set::ObjectSetId;

const CACHE_LIMIT: usize = 4;
const INTENSITY_FLOOR: f32 = 0.0;

pub const GAUSSIAN_REACH: f32 = 3.0;
pub const DISTANCE_HALO_LIMIT: u32 = 64;
pub const MEDIAN_HALO_LIMIT: u32 = 2;
pub const MORPHOLOGY_HALO_LIMIT: u32 = 8;
pub const ENHANCE_HALO_LIMIT: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StainKind {
    Hematoxylin,
    Eosin,
    Residual,
}

impl StainKind {
    pub fn code(self) -> u8 {
        match self {
            Self::Hematoxylin => 0,
            Self::Eosin => 1,
            Self::Residual => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Hematoxylin),
            1 => Some(Self::Eosin),
            2 => Some(Self::Residual),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StainSpec {
    channels: [usize; 3],
    kind: StainKind,
}

impl StainSpec {
    pub fn new(kind: StainKind, channels: [usize; 3]) -> Self {
        assert!(
            channels[0] != channels[1] && channels[0] != channels[2] && channels[1] != channels[2],
            "stain deconvolution reads three distinct channels"
        );
        Self { channels, kind }
    }

    pub fn kind(self) -> StainKind {
        self.kind
    }

    pub fn channels(self) -> [usize; 3] {
        self.channels
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnhanceKind {
    Gradient,
    Tubeness,
    Dog,
}

impl EnhanceKind {
    pub fn code(self) -> u8 {
        match self {
            Self::Gradient => 0,
            Self::Tubeness => 1,
            Self::Dog => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Gradient),
            1 => Some(Self::Tubeness),
            2 => Some(Self::Dog),
            _ => None,
        }
    }
}

pub fn enhancement_halo(sigma: f32, spacing: Spacing, extent: Extent) -> Option<[u32; 3]> {
    if !(sigma.is_finite() && sigma > 0.0) {
        return None;
    }
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut halo = [0u32; 3];
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        let reach = (GAUSSIAN_REACH * sigma / steps[axis]).ceil().max(1.0) as u32;
        let total = reach.checked_add(1)?;
        if total > ENHANCE_HALO_LIMIT || total >= limits[axis] {
            return None;
        }
        halo[axis] = total;
    }
    if halo.iter().all(|value| *value == 0) {
        return None;
    }
    Some(halo)
}

pub fn enhancement_limit(spacing: Spacing, extent: Extent) -> f32 {
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut limit = f32::INFINITY;
    let mut active = false;
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        active = true;
        if limits[axis] <= 2 {
            return 0.0;
        }
        let allowed = (ENHANCE_HALO_LIMIT - 1).min(limits[axis] - 2);
        limit = limit.min(allowed as f32 * steps[axis] / GAUSSIAN_REACH * 0.999);
    }
    if active { limit } else { 0.0 }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnhanceSpec {
    kind: EnhanceKind,
    sigma: f32,
}

impl EnhanceSpec {
    pub fn new(kind: EnhanceKind, sigma: f32) -> Self {
        assert!(
            sigma.is_finite() && sigma > 0.0,
            "an enhancement operator measures a positive sigma"
        );
        Self { kind, sigma }
    }

    pub fn kind(self) -> EnhanceKind {
        self.kind
    }

    pub fn sigma(self) -> f32 {
        self.sigma
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphologyKind {
    Dilate,
    Erode,
    Open,
    Close,
    TopHat,
    BlackHat,
}

impl MorphologyKind {
    pub fn code(self) -> u8 {
        match self {
            Self::Dilate => 0,
            Self::Erode => 1,
            Self::Open => 2,
            Self::Close => 3,
            Self::TopHat => 4,
            Self::BlackHat => 5,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Dilate),
            1 => Some(Self::Erode),
            2 => Some(Self::Open),
            3 => Some(Self::Close),
            4 => Some(Self::TopHat),
            5 => Some(Self::BlackHat),
            _ => None,
        }
    }

    pub fn passes(self) -> u32 {
        match self {
            Self::Dilate | Self::Erode => 1,
            Self::Open | Self::Close | Self::TopHat | Self::BlackHat => 2,
        }
    }

    pub fn subtracts(self) -> bool {
        matches!(self, Self::TopHat | Self::BlackHat)
    }
}

fn morphology_reach(radius: f32, spacing: Spacing, extent: Extent) -> Option<[u32; 3]> {
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut reach = [0u32; 3];
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        let voxels = (radius / steps[axis]).round().max(1.0);
        let ceiling = (MORPHOLOGY_HALO_LIMIT as f32).min(limits[axis] as f32);
        if voxels > ceiling {
            return None;
        }
        reach[axis] = voxels as u32;
        if reach[axis] >= limits[axis] {
            return None;
        }
    }
    Some(reach)
}

pub fn morphology_halo(
    kind: MorphologyKind,
    radius: f32,
    spacing: Spacing,
    extent: Extent,
) -> Option<[u32; 3]> {
    let reach = morphology_reach(radius, spacing, extent)?;
    let passes = kind.passes();
    let limits = [extent.x(), extent.y(), extent.z()];
    let mut halo = [0u32; 3];
    for axis in 0..3 {
        let total = reach[axis].checked_mul(passes)?;
        if total > MORPHOLOGY_HALO_LIMIT || (reach[axis] > 0 && total >= limits[axis]) {
            return None;
        }
        halo[axis] = total;
    }
    Some(halo)
}

pub fn morphology_limit(kind: MorphologyKind, spacing: Spacing, extent: Extent) -> f32 {
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let passes = kind.passes();
    let mut limit = f32::INFINITY;
    let mut active = false;
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        active = true;
        let allowed = (MORPHOLOGY_HALO_LIMIT / passes).min((limits[axis] - 1) / passes);
        if allowed == 0 {
            return 0.0;
        }
        limit = limit.min(allowed as f32 * steps[axis]);
    }
    if active { limit } else { 0.0 }
}

pub fn median_halo(radius: f32, spacing: Spacing, extent: Extent) -> Option<[u32; 3]> {
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut halo = [0u32; 3];
    for axis in 0..3 {
        if limits[axis] <= 1 {
            continue;
        }
        let reach = (radius / steps[axis]).round().max(1.0);
        if reach > MEDIAN_HALO_LIMIT as f32 {
            return None;
        }
        let reach = reach as u32;
        if reach >= limits[axis] {
            return None;
        }
        halo[axis] = reach;
    }
    Some(halo)
}

pub fn distance_halo(max_distance: f32, spacing: Spacing, extent: Extent) -> Option<[u32; 3]> {
    if !(max_distance.is_finite() && max_distance > 0.0) {
        return None;
    }
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let mut halo = [0u32; 3];
    for axis in 0..3 {
        let reach = (max_distance / steps[axis]).ceil() as u32;
        halo[axis] = reach.min(limits[axis].saturating_sub(1));
        if halo[axis] > DISTANCE_HALO_LIMIT {
            return None;
        }
    }
    Some(halo)
}

pub fn distance_limit(spacing: Spacing, extent: Extent) -> f32 {
    let limits = [extent.x(), extent.y(), extent.z()];
    let steps = [spacing.x(), spacing.y(), spacing.z()];
    let diagonal = (0..3)
        .map(|axis| {
            let world = limits[axis] as f32 * steps[axis];
            world * world
        })
        .sum::<f32>()
        .sqrt();
    (0..3)
        .filter(|axis| limits[*axis].saturating_sub(1) > DISTANCE_HALO_LIMIT)
        .map(|axis| DISTANCE_HALO_LIMIT as f32 * steps[axis])
        .fold(diagonal, f32::min)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistanceSpec {
    max_distance: f32,
    set: Option<ObjectSetId>,
}

impl DistanceSpec {
    pub fn new(max_distance: f32, set: Option<ObjectSetId>) -> Self {
        assert!(
            max_distance.is_finite() && max_distance > 0.0,
            "a distance channel caps its range at a positive distance"
        );
        Self { max_distance, set }
    }

    pub fn max_distance(self) -> f32 {
        self.max_distance
    }

    pub fn set(self) -> Option<ObjectSetId> {
        self.set
    }
}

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
pub struct ThresholdSpec {
    threshold: f32,
}

impl ThresholdSpec {
    pub fn new(threshold: f32) -> Self {
        assert!(
            threshold.is_finite(),
            "a threshold operator keeps a finite threshold"
        );
        Self { threshold }
    }

    pub fn threshold(self) -> f32 {
        self.threshold
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MedianSpec {
    radius: f32,
}

impl MedianSpec {
    pub fn new(radius: f32) -> Self {
        assert!(
            radius.is_finite() && radius > 0.0,
            "a median operator filters by a positive radius"
        );
        Self { radius }
    }

    pub fn radius(self) -> f32 {
        self.radius
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphologySpec {
    kind: MorphologyKind,
    radius: f32,
}

impl MorphologySpec {
    pub fn new(kind: MorphologyKind, radius: f32) -> Self {
        assert!(
            radius.is_finite() && radius > 0.0,
            "a morphology operator shapes by a positive radius"
        );
        Self { kind, radius }
    }

    pub fn kind(self) -> MorphologyKind {
        self.kind
    }

    pub fn radius(self) -> f32 {
        self.radius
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
    pub const DEFAULT_ITERATIONS: u32 = 10;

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

pub const PIXEL_STROKE_LIMIT: usize = 4096;

pub const PIXEL_CLASS_LIMIT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelOutput {
    Target,
    Uncertainty,
}

impl PixelOutput {
    pub fn code(self) -> u8 {
        match self {
            Self::Target => 0,
            Self::Uncertainty => 1,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Target),
            1 => Some(Self::Uncertainty),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelStrokeClass {
    Class(u32),
    Erase,
}

impl PixelStrokeClass {
    pub const FOREGROUND: Self = Self::Class(0);
    pub const BACKGROUND: Self = Self::Class(1);
    pub const ERASE_CODE: u8 = 255;

    pub fn code(self) -> u8 {
        match self {
            Self::Class(class) if class < PIXEL_CLASS_LIMIT as u32 => class as u8,
            Self::Class(_) => panic!("a pixel class code sits below the class limit"),
            Self::Erase => Self::ERASE_CODE,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            Self::ERASE_CODE => Some(Self::Erase),
            code if (code as usize) < PIXEL_CLASS_LIMIT => Some(Self::Class(u32::from(code))),
            _ => None,
        }
    }

    pub fn class(self) -> Option<u32> {
        match self {
            Self::Class(class) => Some(class),
            Self::Erase => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PixelStroke {
    frame: u32,
    class: PixelStrokeClass,
    correction: bool,
    radius: f32,
    points: Vec<[f32; 3]>,
}

impl PixelStroke {
    pub fn new(
        frame: u32,
        class: PixelStrokeClass,
        radius: f32,
        points: Vec<[f32; 3]>,
    ) -> Result<Self, grana_base::fault::Fault> {
        Self::build(frame, class, false, radius, points)
    }

    pub fn corrected(
        frame: u32,
        class: PixelStrokeClass,
        radius: f32,
        points: Vec<[f32; 3]>,
    ) -> Result<Self, grana_base::fault::Fault> {
        Self::build(frame, class, true, radius, points)
    }

    fn build(
        frame: u32,
        class: PixelStrokeClass,
        correction: bool,
        radius: f32,
        points: Vec<[f32; 3]>,
    ) -> Result<Self, grana_base::fault::Fault> {
        if !(radius.is_finite() && radius > 0.0) {
            return Err(grana_base::fault::Fault::BrushRadius);
        }
        if points.is_empty() {
            return Err(grana_base::fault::Fault::BrushPoints);
        }
        if points.len() > PIXEL_STROKE_LIMIT {
            return Err(grana_base::fault::Fault::PixelStrokeLimit {
                limit: PIXEL_STROKE_LIMIT,
                points: points.len(),
            });
        }
        if points.iter().flatten().any(|value| !value.is_finite()) {
            return Err(grana_base::fault::Fault::PixelStrokeFinite);
        }
        if let PixelStrokeClass::Class(code) = class
            && code as usize >= PIXEL_CLASS_LIMIT
        {
            return Err(grana_base::fault::Fault::PixelClasses);
        }
        Ok(Self {
            frame,
            class,
            correction,
            radius,
            points,
        })
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn class(&self) -> PixelStrokeClass {
        self.class
    }

    pub fn is_correction(&self) -> bool {
        self.correction
    }

    pub fn with_correction(&self, correction: bool) -> Self {
        Self {
            correction,
            ..self.clone()
        }
    }

    pub fn radius(&self) -> f32 {
        self.radius
    }

    pub fn points(&self) -> &[[f32; 3]] {
        &self.points
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let radius = self.radius * stretch.scalar().unwrap_or(1.0);
        Self {
            frame: self.frame,
            class: self.class,
            correction: self.correction,
            radius,
            points: self
                .points
                .iter()
                .map(|point| stretch.dot(*point))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PixelModelState {
    pub mean: Vec<f64>,
    pub scale: Vec<f64>,
    pub weights: Vec<Vec<f64>>,
    pub bias: Vec<f64>,
    pub counts: Vec<usize>,
    pub accuracy: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PixelModel {
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<Vec<f64>>,
    bias: Vec<f64>,
    counts: Vec<usize>,
    accuracy: f32,
}

impl PixelModel {
    pub fn restore(
        features: usize,
        classes: usize,
        state: PixelModelState,
    ) -> Result<Self, grana_base::fault::Fault> {
        let PixelModelState {
            mean,
            scale,
            weights,
            bias,
            counts,
            accuracy,
        } = state;
        if features == 0
            || classes < 2
            || mean.len() != features
            || scale.len() != features
            || weights.len() != classes
            || weights.iter().any(|row| row.len() != features)
            || bias.len() != classes
            || counts.len() != classes
        {
            return Err(grana_base::fault::Fault::PixelWeights);
        }
        if !mean
            .iter()
            .chain(&scale)
            .chain(weights.iter().flatten())
            .chain(&bias)
            .all(|value| value.is_finite())
        {
            return Err(grana_base::fault::Fault::PixelFinite);
        }
        if scale.iter().any(|value| *value <= 0.0) {
            return Err(grana_base::fault::Fault::PixelPositiveScale);
        }
        if !accuracy.is_finite() {
            return Err(grana_base::fault::Fault::PixelAccuracy);
        }
        Ok(Self {
            mean,
            scale,
            weights,
            bias,
            counts,
            accuracy,
        })
    }

    pub fn fit(
        features: usize,
        classes: usize,
        samples: &[Vec<f64>],
        labels: &[usize],
    ) -> Result<Self, grana_base::fault::Fault> {
        let weights = vec![1.0; labels.len()];
        Self::fit_incremental(features, classes, samples, labels, &weights, None)
    }

    pub fn fit_incremental(
        features: usize,
        classes: usize,
        samples: &[Vec<f64>],
        labels: &[usize],
        weights: &[f64],
        prior: Option<&Self>,
    ) -> Result<Self, grana_base::fault::Fault> {
        let mut counts = vec![0usize; classes];
        for label in labels {
            if *label < classes {
                counts[*label] += 1;
            }
        }
        let prior = prior.map(|model| grana_measure::SoftmaxRegression {
            mean: model.mean.clone(),
            scale: model.scale.clone(),
            weights: model.weights.clone(),
            bias: model.bias.clone(),
            accuracy: model.accuracy,
        });
        let model = grana_measure::train_softmax_weighted(
            samples,
            labels,
            classes,
            weights,
            prior.as_ref(),
        )
        .ok_or(grana_base::fault::Fault::PixelSamples {
            minimum: if prior.is_some() { 1 } else { 2 },
            classes,
            rows: labels.len(),
        })?;
        Self::restore(
            features,
            classes,
            PixelModelState {
                mean: model.mean,
                scale: model.scale,
                weights: model.weights,
                bias: model.bias,
                counts,
                accuracy: model.accuracy,
            },
        )
    }

    pub fn mean(&self) -> &[f64] {
        &self.mean
    }

    pub fn scale(&self) -> &[f64] {
        &self.scale
    }

    pub fn weights(&self) -> &[Vec<f64>] {
        &self.weights
    }

    pub fn bias(&self) -> &[f64] {
        &self.bias
    }

    pub fn counts(&self) -> &[usize] {
        &self.counts
    }

    pub fn samples(&self) -> usize {
        self.counts.iter().sum()
    }

    pub fn accuracy(&self) -> f32 {
        self.accuracy
    }

    fn logits(&self, values: &[f32]) -> Option<Vec<f64>> {
        if values.iter().any(|value| !value.is_finite()) {
            return None;
        }
        let mut logits = self
            .weights
            .iter()
            .zip(&self.bias)
            .map(|(weights, bias)| {
                weights.iter().zip(values).enumerate().fold(
                    *bias,
                    |total, (slot, (weight, value))| {
                        total + weight * (f64::from(*value) - self.mean[slot]) / self.scale[slot]
                    },
                )
            })
            .collect::<Vec<_>>();
        grana_measure::softmax_into(&mut logits);
        Some(logits)
    }

    pub fn probabilities(&self, values: &[f32]) -> Option<Vec<f32>> {
        self.logits(values)
            .map(|values| values.into_iter().map(|value| value as f32).collect())
    }

    pub fn probability(&self, values: &[f32], class: usize) -> Option<f32> {
        self.logits(values)
            .and_then(|probabilities| probabilities.get(class).copied().map(|value| value as f32))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PixelClassifierSpec {
    channels: Vec<usize>,
    sigma: Option<f32>,
    classes: Vec<String>,
    target: usize,
    output: PixelOutput,
    strokes: Vec<PixelStroke>,
    model: Option<PixelModel>,
}

impl PixelClassifierSpec {
    pub fn new(
        channels: Vec<usize>,
        sigma: Option<f32>,
        classes: Vec<String>,
        target: usize,
        strokes: Vec<PixelStroke>,
        model: Option<PixelModel>,
    ) -> Result<Self, grana_base::fault::Fault> {
        if channels.is_empty() {
            return Err(grana_base::fault::Fault::PixelFeatures);
        }
        for (index, channel) in channels.iter().enumerate() {
            if channels[..index].contains(channel) {
                return Err(grana_base::fault::Fault::PixelFeatureRepeat);
            }
        }
        if let Some(sigma) = sigma
            && !(sigma.is_finite() && sigma > 0.0)
        {
            return Err(grana_base::fault::Fault::PixelSmoothSigma);
        }
        if classes.len() < 2
            || classes.len() > PIXEL_CLASS_LIMIT
            || classes.iter().any(|name| name.trim().is_empty())
            || classes
                .iter()
                .enumerate()
                .any(|(index, name)| classes[..index].contains(name))
        {
            return Err(grana_base::fault::Fault::PixelClasses);
        }
        if target >= classes.len() {
            return Err(grana_base::fault::Fault::PixelClasses);
        }
        if strokes.iter().any(|stroke| {
            stroke
                .class()
                .class()
                .is_some_and(|code| code as usize >= classes.len())
        }) {
            return Err(grana_base::fault::Fault::PixelClasses);
        }
        let spec = Self {
            channels,
            sigma,
            classes,
            target,
            output: PixelOutput::Target,
            strokes,
            model,
        };
        if let Some(model) = &spec.model
            && (model.weights.len() != spec.classes.len()
                || model
                    .weights
                    .iter()
                    .any(|row| row.len() != spec.feature_count()))
        {
            return Err(grana_base::fault::Fault::PixelWeights);
        }
        Ok(spec)
    }

    pub fn channels(&self) -> &[usize] {
        &self.channels
    }

    pub fn sigma(&self) -> Option<f32> {
        self.sigma
    }

    pub fn classes(&self) -> &[String] {
        &self.classes
    }

    pub fn target(&self) -> usize {
        self.target
    }

    pub fn output(&self) -> PixelOutput {
        self.output
    }

    pub fn strokes(&self) -> &[PixelStroke] {
        &self.strokes
    }

    pub fn model(&self) -> Option<&PixelModel> {
        self.model.as_ref()
    }

    pub fn feature_count(&self) -> usize {
        self.channels.len() * if self.sigma.is_some() { 2 } else { 1 }
    }

    pub fn features(&self) -> impl Iterator<Item = (usize, Option<f32>)> + '_ {
        self.channels.iter().flat_map(move |channel| {
            [
                Some((*channel, None)),
                self.sigma.map(|sigma| (*channel, Some(sigma))),
            ]
            .into_iter()
            .flatten()
        })
    }

    pub fn with_output(&self, output: PixelOutput) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            self.sigma,
            self.classes.clone(),
            self.target,
            self.strokes.clone(),
            self.model.clone(),
        )?;
        next.output = output;
        Ok(next)
    }

    pub fn with_strokes(
        &self,
        strokes: Vec<PixelStroke>,
    ) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            self.sigma,
            self.classes.clone(),
            self.target,
            strokes,
            self.model.clone(),
        )?;
        next.output = self.output;
        Ok(next)
    }

    pub fn with_channels(&self, channels: Vec<usize>) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            channels,
            self.sigma,
            self.classes.clone(),
            self.target,
            self.annotations(),
            None,
        )?;
        next.output = self.output;
        Ok(next)
    }

    pub fn with_sigma(&self, sigma: Option<f32>) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            sigma,
            self.classes.clone(),
            self.target,
            self.annotations(),
            None,
        )?;
        next.output = self.output;
        Ok(next)
    }

    pub fn with_classes(
        &self,
        classes: Vec<String>,
        target: usize,
    ) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            self.sigma,
            classes,
            target,
            self.annotations(),
            None,
        )?;
        next.output = self.output;
        Ok(next)
    }

    fn annotations(&self) -> Vec<PixelStroke> {
        self.strokes
            .iter()
            .map(|stroke| stroke.with_correction(false))
            .collect()
    }

    pub fn with_target(&self, target: usize) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            self.sigma,
            self.classes.clone(),
            target,
            self.strokes.clone(),
            self.model.clone(),
        )?;
        next.output = self.output;
        Ok(next)
    }

    pub fn with_model(&self, model: Option<PixelModel>) -> Result<Self, grana_base::fault::Fault> {
        let mut next = Self::new(
            self.channels.clone(),
            self.sigma,
            self.classes.clone(),
            self.target,
            self.strokes.clone(),
            model,
        )?;
        next.output = self.output;
        Ok(next)
    }

    fn scaled(&self, stretch: Stretch) -> Self {
        let length = stretch.scalar().unwrap_or(1.0);
        let sigma = self.sigma.map(|sigma| sigma * length);
        let strokes = self
            .strokes
            .iter()
            .map(|stroke| stroke.scaled(stretch))
            .collect();
        let mut next = Self::new(
            self.channels.clone(),
            sigma,
            self.classes.clone(),
            self.target,
            strokes,
            self.model.clone(),
        )
        .expect("a scaled pixel classifier keeps its features");
        next.output = self.output;
        next
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    Mask { set: ObjectSetId },
    Restore(RestoreSpec),
    Smooth(SmoothSpec),
    Threshold(ThresholdSpec),
    Median(MedianSpec),
    Morphology(MorphologySpec),
    Enhance(EnhanceSpec),
    Background(BackgroundSpec),
    Ratio(RatioSpec),
    Bleach,
    Linear(LinearSpec),
    Stain(StainSpec),
    Boolean(BooleanSpec),
    Plugin(PluginSpec),
    PixelClassifier(PixelClassifierSpec),
    Distance(DistanceSpec),
}

impl Operation {
    pub fn mask(&self) -> Option<ObjectSetId> {
        match self {
            Self::Mask { set } => Some(*set),
            Self::Restore(_)
            | Self::Smooth(_)
            | Self::Threshold(_)
            | Self::Median(_)
            | Self::Morphology(_)
            | Self::Enhance(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Stain(_)
            | Self::Boolean(_)
            | Self::Plugin(_)
            | Self::PixelClassifier(_)
            | Self::Distance(_) => None,
        }
    }

    pub fn distance(&self) -> Option<DistanceSpec> {
        match self {
            Self::Distance(spec) => Some(*spec),
            _ => None,
        }
    }

    pub fn bound_set(&self) -> Option<ObjectSetId> {
        match self {
            Self::Mask { set } => Some(*set),
            Self::Distance(spec) => spec.set(),
            _ => None,
        }
    }

    pub fn restore(&self) -> Option<&RestoreSpec> {
        match self {
            Self::Restore(spec) => Some(spec),
            Self::Mask { .. }
            | Self::Smooth(_)
            | Self::Threshold(_)
            | Self::Median(_)
            | Self::Morphology(_)
            | Self::Enhance(_)
            | Self::Background(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Stain(_)
            | Self::Boolean(_)
            | Self::Plugin(_)
            | Self::PixelClassifier(_)
            | Self::Distance(_) => None,
        }
    }

    pub fn smooth(&self) -> Option<f32> {
        match self {
            Self::Smooth(spec) => Some(spec.sigma()),
            _ => None,
        }
    }

    pub fn threshold(&self) -> Option<f32> {
        match self {
            Self::Threshold(spec) => Some(spec.threshold()),
            _ => None,
        }
    }

    pub fn median(&self) -> Option<f32> {
        match self {
            Self::Median(spec) => Some(spec.radius()),
            _ => None,
        }
    }

    pub fn morphology(&self) -> Option<MorphologySpec> {
        match self {
            Self::Morphology(spec) => Some(*spec),
            _ => None,
        }
    }

    pub fn enhancement(&self) -> Option<EnhanceSpec> {
        match self {
            Self::Enhance(spec) => Some(*spec),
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

    pub fn stain(&self) -> Option<StainSpec> {
        match self {
            Self::Stain(spec) => Some(*spec),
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

    pub fn pixel_classifier(&self) -> Option<&PixelClassifierSpec> {
        match self {
            Self::PixelClassifier(spec) => Some(spec),
            _ => None,
        }
    }

    pub fn operands(&self) -> Vec<usize> {
        match self {
            Self::Ratio(spec) => vec![spec.denominator()],
            Self::Linear(spec) => spec.terms().iter().map(|term| term.channel()).collect(),
            Self::Stain(spec) => spec.channels().into_iter().skip(1).collect(),
            Self::Boolean(spec) => spec.channels().to_vec(),
            Self::PixelClassifier(spec) => spec.channels().to_vec(),
            Self::Mask { .. }
            | Self::Restore(_)
            | Self::Smooth(_)
            | Self::Threshold(_)
            | Self::Median(_)
            | Self::Morphology(_)
            | Self::Enhance(_)
            | Self::Background(_)
            | Self::Bleach
            | Self::Plugin(_)
            | Self::Distance(_) => Vec::new(),
        }
    }

    pub fn bleach(&self) -> bool {
        matches!(self, Self::Bleach)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let length = stretch.scalar().unwrap_or(1.0);
        match self {
            Self::Smooth(spec) => Self::Smooth(SmoothSpec::new(spec.sigma() * length)),
            Self::Median(spec) => Self::Median(MedianSpec::new(spec.radius() * length)),
            Self::Morphology(spec) => {
                Self::Morphology(MorphologySpec::new(spec.kind(), spec.radius() * length))
            }
            Self::Enhance(spec) => {
                Self::Enhance(EnhanceSpec::new(spec.kind(), spec.sigma() * length))
            }
            Self::Background(spec) => Self::Background(BackgroundSpec::new(spec.radius() * length)),
            Self::PixelClassifier(spec) => Self::PixelClassifier(spec.scaled(stretch)),
            Self::Distance(spec) => {
                Self::Distance(DistanceSpec::new(spec.max_distance() * length, spec.set()))
            }
            Self::Mask { .. }
            | Self::Restore(_)
            | Self::Threshold(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Stain(_)
            | Self::Boolean(_)
            | Self::Plugin(_) => self.clone(),
        }
    }

    pub fn spread(&self) -> Option<f32> {
        match self {
            Self::Smooth(smooth) => Some(GAUSSIAN_REACH * smooth.sigma()),
            Self::Enhance(enhance) => Some(GAUSSIAN_REACH * enhance.sigma()),
            Self::Median(median) => Some(median.radius()),
            Self::Morphology(morphology) => {
                Some(morphology.radius() * morphology.kind().passes() as f32)
            }
            Self::Background(background) => Some(background.radius()),
            Self::Distance(distance) => Some(distance.max_distance()),
            Self::Mask { .. }
            | Self::Threshold(_)
            | Self::Ratio(_)
            | Self::Bleach
            | Self::Linear(_)
            | Self::Stain(_)
            | Self::Boolean(_)
            | Self::Plugin(_)
            | Self::PixelClassifier(_) => Some(0.0),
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

    pub fn thresholded(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        threshold: f32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            presence_intensity(),
            Operation::Threshold(ThresholdSpec::new(threshold)),
        )
    }

    pub fn median_filtered(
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
            Operation::Median(MedianSpec::new(radius)),
        )
    }

    pub fn morphological(
        kind: MorphologyKind,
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
            Operation::Morphology(MorphologySpec::new(kind, radius)),
        )
    }

    pub fn enhanced(
        kind: EnhanceKind,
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
            Operation::Enhance(EnhanceSpec::new(kind, sigma)),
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

    pub fn stained(
        kind: StainKind,
        channels: [usize; 3],
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
    ) -> Self {
        let source = channels[0];
        Self::new(
            source,
            name,
            tint,
            intensity,
            Operation::Stain(StainSpec::new(kind, channels)),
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

    pub fn pixel_classified(
        spec: PixelClassifierSpec,
        name: impl Into<String>,
        tint: [f32; 3],
    ) -> Self {
        let source = spec.channels()[0];
        Self::new(
            source,
            name,
            tint,
            Intensity::new(0.0, 1.0),
            Operation::PixelClassifier(spec),
        )
    }

    pub fn distanced(
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        max_distance: f32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            Intensity::new(0.0, max_distance),
            Operation::Distance(DistanceSpec::new(max_distance, None)),
        )
    }

    pub fn distance_from_set(
        set: ObjectSetId,
        source: usize,
        name: impl Into<String>,
        tint: [f32; 3],
        max_distance: f32,
    ) -> Self {
        Self::new(
            source,
            name,
            tint,
            Intensity::new(0.0, max_distance),
            Operation::Distance(DistanceSpec::new(max_distance, Some(set))),
        )
    }

    pub fn distance(&self) -> Option<DistanceSpec> {
        self.operation.distance()
    }

    pub fn bound_set(&self) -> Option<ObjectSetId> {
        self.operation.bound_set()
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
            Operation::Stain(spec) => spec.channels()[0],
            Operation::Boolean(spec) => spec
                .channels()
                .first()
                .copied()
                .expect("a boolean combination carries the channels it combines"),
            Operation::PixelClassifier(spec) => spec.channels()[0],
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
            Operation::Stain(spec) => {
                let [first, second, third] = spec.channels();
                Operation::Stain(StainSpec::new(
                    spec.kind(),
                    [
                        rebased(first, removed)?,
                        rebased(second, removed)?,
                        rebased(third, removed)?,
                    ],
                ))
            }
            Operation::Boolean(spec) => Operation::Boolean(BooleanSpec::new(
                spec.operator(),
                spec.channels()
                    .iter()
                    .map(|channel| rebased(*channel, removed))
                    .collect::<Option<Vec<usize>>>()?,
            )),
            Operation::PixelClassifier(spec) => {
                let channels = spec
                    .channels()
                    .iter()
                    .map(|channel| rebased(*channel, removed))
                    .collect::<Option<Vec<usize>>>()?;
                let mut next = PixelClassifierSpec::new(
                    channels,
                    spec.sigma(),
                    spec.classes().to_vec(),
                    spec.target(),
                    spec.strokes().to_vec(),
                    spec.model().cloned(),
                )
                .expect("a rebased pixel classifier keeps its features");
                next.output = spec.output();
                Operation::PixelClassifier(next)
            }
            Operation::Mask { .. }
            | Operation::Restore(_)
            | Operation::Smooth(_)
            | Operation::Threshold(_)
            | Operation::Median(_)
            | Operation::Morphology(_)
            | Operation::Enhance(_)
            | Operation::Background(_)
            | Operation::Bleach
            | Operation::Plugin(_)
            | Operation::Distance(_) => self.operation.clone(),
        };
        let source = match &operation {
            Operation::PixelClassifier(spec) => spec.channels()[0],
            Operation::Stain(spec) => spec.channels()[0],
            _ => rebased(self.source, removed)?,
        };
        Some(Self {
            name: self.name.clone(),
            tint: self.tint,
            intensity: self.intensity,
            source,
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

    pub fn threshold(&self) -> Option<f32> {
        self.operation.threshold()
    }

    pub fn median(&self) -> Option<f32> {
        self.operation.median()
    }

    pub fn morphology(&self) -> Option<MorphologySpec> {
        self.operation.morphology()
    }

    pub fn enhancement(&self) -> Option<EnhanceSpec> {
        self.operation.enhancement()
    }

    pub fn background(&self) -> Option<f32> {
        self.operation.background()
    }

    pub fn pixel_classifier(&self) -> Option<&PixelClassifierSpec> {
        self.operation.pixel_classifier()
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
            Operation::Boolean(_) | Operation::Threshold(_) => presence_info(&self.name, self.tint),
            Operation::Morphology(morphology)
                if source.semantics() == VoxelSemantics::Presence
                    && !morphology.kind().subtracts() =>
            {
                presence_info(&self.name, self.tint)
            }
            Operation::Restore(_) | Operation::Bleach => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                VoxelFormat::F32,
            )
            .with_illumination(source.illumination()),
            Operation::Smooth(_)
            | Operation::Median(_)
            | Operation::Morphology(_)
            | Operation::Enhance(_)
            | Operation::Background(_)
            | Operation::Plugin(_) => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                VoxelFormat::F32,
            )
            .with_no_data(NoData::F32(f32::NAN))
            .with_illumination(source.illumination()),
            Operation::Ratio(_) | Operation::Linear(_) | Operation::Stain(_) => ChannelInfo::new(
                self.name.clone(),
                self.tint,
                Statistics::declared(self.intensity, VoxelSemantics::Scalar),
                VoxelFormat::F32,
            )
            .with_no_data(NoData::F32(f32::NAN)),
            Operation::PixelClassifier(_) => pixel_classifier_info(&self.name, self.tint),
            Operation::Distance(_) => distance_info(&self.name, self.tint, self.intensity),
        }
    }
}

fn presence_intensity() -> Intensity {
    Intensity::new(0.0, 1.0)
}

pub fn distance_info(name: &str, tint: [f32; 3], intensity: Intensity) -> ChannelInfo {
    ChannelInfo::new(
        name.to_string(),
        tint,
        Statistics::declared(intensity, VoxelSemantics::Scalar),
        VoxelFormat::F32,
    )
    .with_no_data(NoData::F32(f32::NAN))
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
            spec.bound_set().is_some(),
            "a bound channel follows an object set"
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
) -> Result<Vec<ChannelInfo>, grana_base::fault::Fault> {
    let mut channels = base.to_vec();
    let mut infos = Vec::with_capacity(specs.len());
    for spec in specs {
        let source = channels.get(spec.source()).ok_or_else(|| {
            grana_base::fault::Fault::DerivedReadsMissing {
                name: spec.name().to_string(),
            }
        })?;
        if let Some(operand) = spec
            .operation()
            .operands()
            .into_iter()
            .find(|operand| *operand >= channels.len())
        {
            return Err(grana_base::fault::Fault::DerivedOperandMissing {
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

pub fn pixel_classifier_info(name: &str, tint: [f32; 3]) -> ChannelInfo {
    ChannelInfo::new(
        name.to_string(),
        tint,
        Statistics::declared(Intensity::new(0.0, 1.0), VoxelSemantics::Scalar),
        VoxelFormat::F32,
    )
    .with_no_data(NoData::F32(f32::NAN))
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
            grana_base::alert!("the mask binding lock was poisoned; the binding is refreshed");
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

    pub fn mask(&self, time: u32, level: Level) -> Result<Arc<Mask>, grana_base::fault::Fault> {
        let (gate, radius, stamp) = {
            let held = self
                .bound
                .lock()
                .map_err(|_| grana_base::fault::Fault::InternalFault {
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
