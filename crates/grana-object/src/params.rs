use grana_core::{Reach, Stretch};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Polarity {
    #[default]
    Auto,
    Bright,
    Dark,
}

impl Polarity {
    pub fn inverted(self) -> Option<bool> {
        match self {
            Self::Auto => None,
            Self::Bright => Some(false),
            Self::Dark => Some(true),
        }
    }

    pub fn dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Auto => 0,
            Self::Bright => 1,
            Self::Dark => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Auto),
            1 => Some(Self::Bright),
            2 => Some(Self::Dark),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceCut {
    split: f32,
    min_volume: f32,
    min_sphericity: f32,
    min_mean_intensity: f32,
}

impl SurfaceCut {
    pub fn new(split: f32, min_volume: f32, min_sphericity: f32, min_mean_intensity: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&split),
            "a surface split is a fraction of the peak reach"
        );
        assert!(
            min_volume.is_finite() && min_volume >= 0.0,
            "a surface volume filter must be a non-negative volume"
        );
        assert!(
            (0.0..=1.0).contains(&min_sphericity),
            "a surface sphericity filter is a unit fraction"
        );
        assert!(
            (0.0..=1.0).contains(&min_mean_intensity),
            "a surface intensity filter is a unit fraction"
        );
        Self {
            split,
            min_volume,
            min_sphericity,
            min_mean_intensity,
        }
    }

    pub fn split(self) -> f32 {
        self.split
    }

    pub fn min_volume(self) -> f32 {
        self.min_volume
    }

    pub fn min_sphericity(self) -> f32 {
        self.min_sphericity
    }

    pub fn min_mean_intensity(self) -> f32 {
        self.min_mean_intensity
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotParams {
    diameter: Reach,
    threshold: f32,
}

impl SpotParams {
    pub const FIELD_COUNT: usize = 4;

    pub fn new(diameter: Reach, threshold: f32) -> Self {
        assert!(
            diameter.positive(),
            "a spot diameter must be a positive length on every axis"
        );
        assert!(
            threshold.is_finite() && threshold >= 0.0,
            "a spot threshold must be a non-negative contrast"
        );
        Self {
            diameter,
            threshold,
        }
    }

    pub fn diameter(self) -> Reach {
        self.diameter
    }

    pub fn threshold(self) -> f32 {
        self.threshold
    }

    pub fn field(&self, index: usize) -> Option<f32> {
        match index {
            0..=2 => self.diameter.along(index),
            3 => Some(self.threshold),
            _ => None,
        }
    }

    pub fn set_field(&mut self, index: usize, value: f32) -> bool {
        match index {
            0..=2 => match self.diameter.with_axis(index, value) {
                Some(diameter) => {
                    self.diameter = diameter;
                    true
                }
                None => false,
            },
            3 => self.set_threshold(value),
            _ => false,
        }
    }

    pub(crate) fn set_threshold(&mut self, threshold: f32) -> bool {
        if !threshold.is_finite() || threshold < 0.0 {
            return false;
        }
        self.threshold = threshold;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceFilter {
    opening: f32,
    closing: f32,
    min_sphericity: f32,
    min_mean_intensity: f32,
}

impl SurfaceFilter {
    pub fn new(opening: f32, closing: f32, min_sphericity: f32, min_mean_intensity: f32) -> Self {
        assert!(
            opening.is_finite() && opening >= 0.0,
            "a surface opening radius is a non-negative length"
        );
        assert!(
            closing.is_finite() && closing >= 0.0,
            "a surface closing radius is a non-negative length"
        );
        assert!(
            (0.0..=1.0).contains(&min_sphericity),
            "a surface sphericity filter is a unit fraction"
        );
        assert!(
            (0.0..=1.0).contains(&min_mean_intensity),
            "a surface intensity filter is a unit fraction"
        );
        Self {
            opening,
            closing,
            min_sphericity,
            min_mean_intensity,
        }
    }

    pub fn opening(self) -> f32 {
        self.opening
    }

    pub fn closing(self) -> f32 {
        self.closing
    }

    pub fn min_sphericity(self) -> f32 {
        self.min_sphericity
    }

    pub fn min_mean_intensity(self) -> f32 {
        self.min_mean_intensity
    }

    pub(crate) fn set_opening(&mut self, opening: f32) -> bool {
        if !opening.is_finite() || opening < 0.0 {
            return false;
        }
        self.opening = opening;
        true
    }

    pub(crate) fn set_closing(&mut self, closing: f32) -> bool {
        if !closing.is_finite() || closing < 0.0 {
            return false;
        }
        self.closing = closing;
        true
    }

    pub(crate) fn set_min_sphericity(&mut self, min_sphericity: f32) -> bool {
        if !(0.0..=1.0).contains(&min_sphericity) {
            return false;
        }
        self.min_sphericity = min_sphericity;
        true
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let length = match stretch.scalar() {
            Some(length) => length,
            None if self.opening == 0.0 && self.closing == 0.0 => 1.0,
            None => {
                panic!("a non-uniform voxel size cannot carry a surface opening or closing radius")
            }
        };
        Self::new(
            self.opening * length,
            self.closing * length,
            self.min_sphericity,
            self.min_mean_intensity,
        )
    }

    pub(crate) fn set_min_mean_intensity(&mut self, min_mean_intensity: f32) -> bool {
        if !(0.0..=1.0).contains(&min_mean_intensity) {
            return false;
        }
        self.min_mean_intensity = min_mean_intensity;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Threshold {
    Local(f32),
    Absolute(f32),
}

impl Threshold {
    pub fn local(value: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&value),
            "a local threshold is a fraction of the local intensity range"
        );
        Self::Local(value)
    }

    pub fn absolute(value: f32) -> Self {
        assert!(
            value.is_finite(),
            "an absolute threshold is a raw intensity"
        );
        Self::Absolute(value)
    }

    pub fn value(self) -> f32 {
        match self {
            Self::Local(value) | Self::Absolute(value) => value,
        }
    }

    pub fn is_absolute(self) -> bool {
        matches!(self, Self::Absolute(_))
    }

    fn valid(self) -> bool {
        match self {
            Self::Local(value) => (0.0..=1.0).contains(&value),
            Self::Absolute(value) => value.is_finite(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceParams {
    threshold: Threshold,
    grain: Reach,
    split: f32,
    min_volume: f32,
    filter: SurfaceFilter,
    polarity: Polarity,
}

impl SurfaceParams {
    pub const FIELD_COUNT: usize = 10;
    pub fn new(
        threshold: Threshold,
        grain: Reach,
        split: f32,
        min_volume: f32,
        filter: SurfaceFilter,
    ) -> Self {
        assert!(threshold.valid(), "a surface threshold is well formed");
        assert!(
            (0.0..=1.0).contains(&split),
            "a surface split is a fraction of the peak reach"
        );
        assert!(
            min_volume.is_finite() && min_volume >= 0.0,
            "a surface volume filter must be a non-negative volume"
        );
        Self {
            threshold,
            grain,
            split,
            min_volume,
            filter,
            polarity: Polarity::Auto,
        }
    }

    pub fn threshold(self) -> Threshold {
        self.threshold
    }

    pub fn polarity(self) -> Polarity {
        self.polarity
    }

    pub fn with_polarity(mut self, polarity: Polarity) -> Self {
        self.polarity = polarity;
        self
    }

    pub fn grain(self) -> Reach {
        self.grain
    }

    pub fn split(self) -> f32 {
        self.split
    }

    pub fn min_volume(self) -> f32 {
        self.min_volume
    }

    pub fn filter(self) -> SurfaceFilter {
        self.filter
    }

    pub fn opening(self) -> f32 {
        self.filter.opening()
    }

    pub fn closing(self) -> f32 {
        self.filter.closing()
    }

    pub fn min_sphericity(self) -> f32 {
        self.filter.min_sphericity()
    }

    pub fn min_mean_intensity(self) -> f32 {
        self.filter.min_mean_intensity()
    }

    pub fn cut(self) -> SurfaceCut {
        SurfaceCut::new(
            self.split,
            self.min_volume,
            self.filter.min_sphericity(),
            self.filter.min_mean_intensity(),
        )
    }

    pub fn field(&self, index: usize) -> Option<f32> {
        match index {
            0 => Some(self.threshold.value()),
            1..=3 => self.grain.along(index - 1),
            4 => Some(self.split),
            5 => Some(self.min_volume),
            6 => Some(self.filter.opening()),
            7 => Some(self.filter.closing()),
            8 => Some(self.filter.min_sphericity()),
            9 => Some(self.filter.min_mean_intensity()),
            _ => None,
        }
    }

    pub fn set_field(&mut self, index: usize, value: f32) -> bool {
        match index {
            0 => self.set_threshold(match self.threshold {
                Threshold::Local(_) => Threshold::Local(value),
                Threshold::Absolute(_) => Threshold::Absolute(value),
            }),
            1..=3 => match self.grain.with_axis(index - 1, value) {
                Some(grain) => {
                    self.grain = grain;
                    true
                }
                None => false,
            },
            4 => self.set_split(value),
            5 => self.set_min_volume(value),
            6 => self.filter.set_opening(value),
            7 => self.filter.set_closing(value),
            8 => self.filter.set_min_sphericity(value),
            9 => self.filter.set_min_mean_intensity(value),
            _ => false,
        }
    }

    pub fn set_threshold(&mut self, threshold: Threshold) -> bool {
        if !threshold.valid() {
            return false;
        }
        self.threshold = threshold;
        true
    }

    pub(crate) fn set_split(&mut self, split: f32) -> bool {
        if !(0.0..=1.0).contains(&split) {
            return false;
        }
        self.split = split;
        true
    }

    pub(crate) fn set_min_volume(&mut self, min_volume: f32) -> bool {
        if !min_volume.is_finite() || min_volume < 0.0 {
            return false;
        }
        self.min_volume = min_volume;
        true
    }

    pub fn set_filter(&mut self, filter: SurfaceFilter) {
        self.filter = filter;
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilamentParams {
    threshold: Threshold,
    min_length: f32,
    min_diameter: f32,
    max_diameter: f32,
    polarity: Polarity,
}

impl FilamentParams {
    pub const FIELD_COUNT: usize = 4;

    pub fn new(
        threshold: Threshold,
        min_length: f32,
        min_diameter: f32,
        max_diameter: f32,
    ) -> Self {
        assert!(threshold.valid(), "a filament threshold is well formed");
        assert!(
            min_length.is_finite() && min_length > 0.0,
            "a filament length filter must be a positive length"
        );
        assert!(
            min_diameter.is_finite() && min_diameter >= 0.0 && max_diameter >= min_diameter,
            "a filament diameter filter spans a non negative length range"
        );
        Self {
            threshold,
            min_length,
            min_diameter,
            max_diameter,
            polarity: Polarity::Auto,
        }
    }

    pub fn threshold(self) -> Threshold {
        self.threshold
    }

    pub fn polarity(self) -> Polarity {
        self.polarity
    }

    pub fn with_polarity(mut self, polarity: Polarity) -> Self {
        self.polarity = polarity;
        self
    }

    pub fn min_length(self) -> f32 {
        self.min_length
    }

    pub fn min_diameter(self) -> f32 {
        self.min_diameter
    }

    pub fn max_diameter(self) -> f32 {
        self.max_diameter
    }

    pub fn field(&self, index: usize) -> Option<f32> {
        match index {
            0 => Some(self.threshold.value()),
            1 => Some(self.min_length),
            2 => Some(self.min_diameter),
            3 => Some(self.max_diameter),
            _ => None,
        }
    }

    pub fn set_field(&mut self, index: usize, value: f32) -> bool {
        match index {
            0 => self.set_threshold(match self.threshold {
                Threshold::Local(_) => Threshold::Local(value),
                Threshold::Absolute(_) => Threshold::Absolute(value),
            }),
            1 => self.set_min_length(value),
            2 => self.set_min_diameter(value),
            3 => self.set_max_diameter(value),
            _ => false,
        }
    }

    pub fn set_threshold(&mut self, threshold: Threshold) -> bool {
        if !threshold.valid() {
            return false;
        }
        self.threshold = threshold;
        true
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        let length = stretch
            .scalar()
            .expect("a non-uniform voxel size cannot carry a filament length");
        Self::new(
            self.threshold,
            self.min_length * length,
            self.min_diameter * length,
            self.max_diameter * length,
        )
        .with_polarity(self.polarity)
    }

    pub(crate) fn set_min_length(&mut self, min_length: f32) -> bool {
        if !min_length.is_finite() || min_length <= 0.0 {
            return false;
        }
        self.min_length = min_length;
        true
    }

    pub(crate) fn set_min_diameter(&mut self, min_diameter: f32) -> bool {
        if !min_diameter.is_finite() || min_diameter < 0.0 || min_diameter > self.max_diameter {
            return false;
        }
        self.min_diameter = min_diameter;
        true
    }

    pub(crate) fn set_max_diameter(&mut self, max_diameter: f32) -> bool {
        if !max_diameter.is_finite() || max_diameter < 0.0 || max_diameter < self.min_diameter {
            return false;
        }
        self.max_diameter = max_diameter;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellParams {
    reach: f32,
    grain: Reach,
}

impl CellParams {
    pub const FIELD_COUNT: usize = 4;

    pub fn new(reach: f32, grain: Reach) -> Self {
        assert!(
            reach.is_finite() && reach > 0.0,
            "a cell reach is a positive multiple of the nucleus radius"
        );
        Self { reach, grain }
    }

    pub fn reach(self) -> f32 {
        self.reach
    }

    pub fn grain(self) -> Reach {
        self.grain
    }

    pub fn field(&self, index: usize) -> Option<f32> {
        match index {
            0 => Some(self.reach),
            1..=3 => self.grain.along(index - 1),
            _ => None,
        }
    }

    pub fn set_field(&mut self, index: usize, value: f32) -> bool {
        match index {
            0 => self.set_reach(value),
            1..=3 => match self.grain.with_axis(index - 1, value) {
                Some(grain) => {
                    self.grain = grain;
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    pub(crate) fn set_reach(&mut self, reach: f32) -> bool {
        if !reach.is_finite() || reach <= 0.0 {
            return false;
        }
        self.reach = reach;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackEvents {
    division: bool,
    division_range: Reach,
    merge: bool,
    merge_range: Reach,
    merge_overlap: f32,
}

impl TrackEvents {
    pub fn new(
        division: bool,
        division_range: Reach,
        merge: bool,
        merge_range: Reach,
        merge_overlap: f32,
    ) -> Self {
        assert!(
            division_range.positive(),
            "a division range is a positive length on every axis"
        );
        assert!(
            merge_range.positive(),
            "a merge range is a positive length on every axis"
        );
        assert!(
            (0.0..=1.0).contains(&merge_overlap),
            "a merge overlap is a fraction of the summed radii"
        );
        Self {
            division,
            division_range,
            merge,
            merge_range,
            merge_overlap,
        }
    }

    pub fn division(self) -> bool {
        self.division
    }

    pub fn division_range(self) -> Reach {
        self.division_range
    }

    pub fn merge(self) -> bool {
        self.merge
    }

    pub fn merge_range(self) -> Reach {
        self.merge_range
    }

    pub fn merge_overlap(self) -> f32 {
        self.merge_overlap
    }

    pub fn with_division(self, division: bool) -> Self {
        Self { division, ..self }
    }

    pub fn with_division_range(self, division_range: Reach) -> Self {
        assert!(
            division_range.positive(),
            "a division range is a positive length on every axis"
        );
        Self {
            division_range,
            ..self
        }
    }

    pub fn with_merge(self, merge: bool) -> Self {
        Self { merge, ..self }
    }

    pub fn with_merge_range(self, merge_range: Reach) -> Self {
        assert!(
            merge_range.positive(),
            "a merge range is a positive length on every axis"
        );
        Self {
            merge_range,
            ..self
        }
    }

    pub fn with_merge_overlap(self, merge_overlap: f32) -> Self {
        assert!(
            (0.0..=1.0).contains(&merge_overlap),
            "a merge overlap is a fraction of the summed radii"
        );
        Self {
            merge_overlap,
            ..self
        }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::new(
            self.division,
            self.division_range.scaled(stretch),
            self.merge,
            self.merge_range.scaled(stretch),
            self.merge_overlap,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SpineParams;

impl SpineParams {
    pub const FIELD_COUNT: usize = 0;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackParams {
    max_step: Reach,
    max_gap: u32,
    events: TrackEvents,
}

impl TrackParams {
    pub fn new(max_step: Reach, max_gap: u32, events: TrackEvents) -> Self {
        assert!(
            max_step.positive(),
            "a tracking step is a positive length on every axis"
        );
        Self {
            max_step,
            max_gap,
            events,
        }
    }

    pub fn max_step(self) -> Reach {
        self.max_step
    }

    pub fn max_gap(self) -> u32 {
        self.max_gap
    }

    pub fn events(self) -> TrackEvents {
        self.events
    }

    pub fn division(self) -> bool {
        self.events.division()
    }

    pub fn division_range(self) -> Reach {
        self.events.division_range()
    }

    pub fn merge(self) -> bool {
        self.events.merge()
    }

    pub fn merge_range(self) -> Reach {
        self.events.merge_range()
    }

    pub fn merge_overlap(self) -> f32 {
        self.events.merge_overlap()
    }

    pub fn with_max_step(self, max_step: Reach) -> Self {
        assert!(
            max_step.positive(),
            "a tracking step is a positive length on every axis"
        );
        Self { max_step, ..self }
    }

    pub fn with_max_gap(self, max_gap: u32) -> Self {
        Self { max_gap, ..self }
    }

    pub fn with_events(self, events: TrackEvents) -> Self {
        Self { events, ..self }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self {
            max_step: self.max_step.scaled(stretch),
            max_gap: self.max_gap,
            events: self.events.scaled(stretch),
        }
    }
}
