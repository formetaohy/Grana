use std::sync::Arc;

use grana_object::{ClusterSpec, LocalizationFilter, LocalizationSpec};
use grana_volume::Region;

use super::depth::LocalizationDepth;
use super::group::Groups;
use super::stack::LocalizationStack;

const THRESHOLD: f32 = 1.0 / 7.0;

#[derive(Clone, Debug, PartialEq)]
pub struct NeNa {
    bins: Vec<f32>,
    counts: Vec<f32>,
    fit: Vec<f32>,
    precision: f32,
}

impl NeNa {
    pub fn checked(
        bins: Vec<f32>,
        counts: Vec<f32>,
        fit: Vec<f32>,
        precision: f32,
    ) -> Option<Self> {
        if bins.len() != counts.len()
            || bins.len() != fit.len()
            || !precision.is_finite()
            || precision <= 0.0
            || bins
                .iter()
                .chain(&counts)
                .chain(&fit)
                .any(|value| !value.is_finite())
        {
            return None;
        }
        Some(Self {
            bins,
            counts,
            fit,
            precision,
        })
    }

    pub(super) fn new(bins: Vec<f32>, counts: Vec<f32>, fit: Vec<f32>, precision: f32) -> Self {
        assert_eq!(
            bins.len(),
            counts.len(),
            "a NeNA histogram labels every bin it counts"
        );
        assert_eq!(
            bins.len(),
            fit.len(),
            "a NeNA histogram fits every bin it counts"
        );
        assert!(
            precision.is_finite() && precision > 0.0,
            "a NeNA fit yields a positive localization precision"
        );
        Self {
            bins,
            counts,
            fit,
            precision,
        }
    }

    pub fn bins(&self) -> &[f32] {
        &self.bins
    }

    pub fn counts(&self) -> &[f32] {
        &self.counts
    }

    pub fn fit(&self) -> &[f32] {
        &self.fit
    }

    pub fn precision(&self) -> f32 {
        self.precision
    }

    pub fn pairs(&self) -> f64 {
        self.counts.iter().map(|count| f64::from(*count)).sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frc {
    frequencies: Vec<f32>,
    curve: Vec<f32>,
    smooth: Vec<f32>,
    resolution: Option<f32>,
    scoped: bool,
}

impl Frc {
    pub const THRESHOLD: f32 = THRESHOLD;

    pub fn checked(
        frequencies: Vec<f32>,
        curve: Vec<f32>,
        smooth: Vec<f32>,
        resolution: Option<f32>,
        scoped: bool,
    ) -> Option<Self> {
        if frequencies.len() != curve.len()
            || frequencies.len() != smooth.len()
            || frequencies
                .iter()
                .chain(&curve)
                .chain(&smooth)
                .any(|value| !value.is_finite())
            || resolution.is_some_and(|value| !value.is_finite() || value <= 0.0)
        {
            return None;
        }
        Some(Self {
            frequencies,
            curve,
            smooth,
            resolution,
            scoped,
        })
    }

    pub(super) fn new(
        frequencies: Vec<f32>,
        curve: Vec<f32>,
        smooth: Vec<f32>,
        resolution: Option<f32>,
        scoped: bool,
    ) -> Self {
        assert_eq!(
            frequencies.len(),
            curve.len(),
            "an FRC curve labels every ring it correlates"
        );
        assert_eq!(
            frequencies.len(),
            smooth.len(),
            "an FRC curve smooths every ring it correlates"
        );
        if let Some(resolution) = resolution {
            assert!(
                resolution.is_finite() && resolution > 0.0,
                "an FRC resolution is a positive length"
            );
        }
        Self {
            frequencies,
            curve,
            smooth,
            resolution,
            scoped,
        }
    }

    pub fn frequencies(&self) -> &[f32] {
        &self.frequencies
    }

    pub fn curve(&self) -> &[f32] {
        &self.curve
    }

    pub fn smooth(&self) -> &[f32] {
        &self.smooth
    }

    pub fn resolution(&self) -> Option<f32> {
        self.resolution
    }

    pub fn scoped(&self) -> bool {
        self.scoped
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationImage {
    size: [u32; 2],
    pixels: Arc<[u8]>,
}

impl LocalizationImage {
    pub fn checked(size: [u32; 2], pixels: Vec<u8>) -> Option<Self> {
        if size[0] == 0 || size[1] == 0 {
            return None;
        }
        let expected = usize::try_from(
            u64::from(size[0])
                .checked_mul(u64::from(size[1]))?
                .checked_mul(4)?,
        )
        .ok()?;
        (pixels.len() == expected).then(|| Self {
            size,
            pixels: pixels.into(),
        })
    }

    pub(super) fn new(size: [u32; 2], pixels: Vec<u8>) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a localization image covers at least one pixel"
        );
        assert_eq!(
            pixels.len(),
            size[0] as usize * size[1] as usize * 4,
            "a localization image holds four bytes per pixel"
        );
        Self {
            size,
            pixels: pixels.into(),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn shared(&self) -> Arc<[u8]> {
        Arc::clone(&self.pixels)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalizationGeometry {
    origin: [f32; 2],
    pixel: f32,
    size: [u32; 2],
    blur: f32,
    border: u32,
}

impl LocalizationGeometry {
    pub const MAXIMUM: u32 = 65_535;

    pub fn checked(
        origin: [f32; 2],
        pixel: f32,
        size: [u32; 2],
        blur: f32,
        border: u32,
    ) -> Option<Self> {
        if size[0] == 0
            || size[1] == 0
            || size[0] > Self::MAXIMUM
            || size[1] > Self::MAXIMUM
            || !(pixel.is_finite() && pixel > 0.0)
            || origin.iter().any(|value| !value.is_finite())
            || !(blur.is_finite() && blur >= 0.0)
        {
            return None;
        }
        let sides = border.checked_mul(2)?.checked_add(1)?;
        if size.iter().any(|extent| *extent < sides) {
            return None;
        }
        Some(Self {
            origin,
            pixel,
            size,
            blur,
            border,
        })
    }

    pub(super) fn new(
        origin: [f32; 2],
        pixel: f32,
        size: [u32; 2],
        blur: f32,
        border: u32,
    ) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a localization geometry covers at least one pixel"
        );
        assert!(
            pixel.is_finite() && pixel > 0.0,
            "a localization geometry rasterizes at a positive pixel size"
        );
        assert!(
            origin.iter().all(|value| value.is_finite()),
            "a localization geometry starts at a finite origin"
        );
        assert!(
            blur.is_finite() && blur >= 0.0,
            "a localization geometry blurs by a non-negative width"
        );
        Self {
            origin,
            pixel,
            size,
            blur,
            border,
        }
    }

    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }

    pub fn pixel(&self) -> f32 {
        self.pixel
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn blur(&self) -> f32 {
        self.blur
    }

    pub fn border(&self) -> u32 {
        self.border
    }

    pub fn rows(&self) -> u64 {
        u64::from(self.size[0]) * u64::from(self.size[1])
    }

    pub(crate) fn renderable(&self) -> bool {
        self.size[0] <= Self::MAXIMUM && self.size[1] <= Self::MAXIMUM && self.rows() > 0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationReportParts {
    pub spec: LocalizationSpec,
    pub filter: LocalizationFilter,
    pub region: Option<Region>,
    pub pixel: f32,
    pub origin: [f32; 2],
    pub extent: [f32; 2],
    pub localizations: u64,
    pub geometry: LocalizationGeometry,
    pub density: f32,
    pub nena: Option<NeNa>,
    pub frc: Frc,
    pub groups: Groups,
    pub suggested: ClusterSpec,
    pub stack: LocalizationStack,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocalizationReport {
    pub(super) spec: LocalizationSpec,
    pub(super) filter: LocalizationFilter,
    pub(super) region: Option<Region>,
    pub(super) pixel: f32,
    pub(super) origin: [f32; 2],
    pub(super) extent: [f32; 2],
    pub(super) localizations: u64,
    pub(super) geometry: LocalizationGeometry,
    pub(super) density: f32,
    pub(super) nena: Option<NeNa>,
    pub(super) frc: Frc,
    pub(super) groups: Groups,
    pub(super) suggested: ClusterSpec,
    pub(super) stack: LocalizationStack,
}

impl LocalizationReport {
    pub fn parts(&self) -> LocalizationReportParts {
        LocalizationReportParts {
            spec: self.spec,
            filter: self.filter,
            region: self.region,
            pixel: self.pixel,
            origin: self.origin,
            extent: self.extent,
            localizations: self.localizations,
            geometry: self.geometry,
            density: self.density,
            nena: self.nena.clone(),
            frc: self.frc.clone(),
            groups: self.groups.clone(),
            suggested: self.suggested,
            stack: self.stack.clone(),
        }
    }

    pub fn restore(parts: LocalizationReportParts) -> Option<Self> {
        let LocalizationReportParts {
            spec,
            filter,
            region,
            pixel,
            origin,
            extent,
            localizations,
            geometry,
            density,
            nena,
            frc,
            groups,
            suggested,
            stack,
        } = parts;
        if !pixel.is_finite()
            || pixel <= 0.0
            || !density.is_finite()
            || density < 0.0
            || localizations == 0
            || origin.iter().any(|value| !value.is_finite())
            || extent
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
            || !suggested.radius().is_finite()
            || suggested.radius() <= 0.0
            || suggested.minimum() == 0
            || filter.photons() < 0.0
            || filter.photons() > LocalizationFilter::PHOTONS_MAXIMUM
            || filter.precision() < 0.0
            || filter.precision() > LocalizationFilter::PRECISION_MAXIMUM
            || filter != spec.filter()
        {
            return None;
        }
        Some(Self {
            spec,
            filter,
            region,
            pixel,
            origin,
            extent,
            localizations,
            geometry,
            density,
            nena,
            frc,
            groups,
            suggested,
            stack,
        })
    }

    pub fn spec(&self) -> LocalizationSpec {
        self.spec
    }

    pub fn filter(&self) -> LocalizationFilter {
        self.filter
    }

    pub fn region(&self) -> Option<Region> {
        self.region
    }

    pub fn pixel(&self) -> f32 {
        self.pixel
    }

    pub fn origin(&self) -> [f32; 2] {
        self.origin
    }

    pub fn extent(&self) -> [f32; 2] {
        self.extent
    }

    pub fn localizations(&self) -> u64 {
        self.localizations
    }

    pub fn geometry(&self) -> LocalizationGeometry {
        self.geometry
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    pub fn nena(&self) -> Option<&NeNa> {
        self.nena.as_ref()
    }

    pub fn frc(&self) -> &Frc {
        &self.frc
    }

    pub fn groups(&self) -> &Groups {
        &self.groups
    }

    pub fn suggested_clusters(&self) -> ClusterSpec {
        self.suggested
    }

    pub fn stack(&self) -> &LocalizationStack {
        &self.stack
    }

    pub fn depth(&self) -> LocalizationDepth {
        self.stack.depth()
    }
}
