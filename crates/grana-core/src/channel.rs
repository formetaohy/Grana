use std::sync::Arc;

use crate::{
    Appearance, Histogram, Illumination, Intensity, Measured, NoData, Prior, Ramp, Statistics,
    VoxelFormat, VoxelSemantics,
};

const BITS: usize = crate::CHANNEL_LIMIT;

const TRIM: f32 = 0.005;

const BRIGHT_SHARE: f32 = 0.01;

const TINTS: [[f32; 3]; 8] = [
    [0.25, 0.55, 1.00],
    [0.20, 0.95, 0.35],
    [1.00, 0.25, 0.55],
    [1.00, 0.72, 0.20],
    [0.60, 0.40, 1.00],
    [0.20, 0.90, 0.90],
    [1.00, 0.45, 0.20],
    [0.85, 0.85, 0.30],
];

pub fn tint_of(channel: u32) -> [f32; 3] {
    TINTS[channel as usize % TINTS.len()]
}

pub fn tint_for_name(name: &str) -> Option<[f32; 3]> {
    let text = name.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    if text.contains("dapi") || text.contains("hoechst") {
        Some([0.15, 0.35, 1.0])
    } else if text.contains("texas red")
        || text.contains("texasred")
        || text.contains("tritc")
        || text.contains("cy3")
        || text.contains("af555")
        || text.contains("af568")
        || text.contains("mcherry")
    {
        Some([1.0, 0.2, 0.2])
    } else if text.contains("cy5") || text.contains("af647") || text.contains("alexa 647") {
        Some([0.9, 0.2, 1.0])
    } else if text.contains("fitc")
        || text.contains("gfp")
        || text.contains("af488")
        || text.contains("alexa 488")
    {
        Some([0.2, 0.95, 0.35])
    } else if text.contains("dic")
        || text.contains("brightfield")
        || text.contains("phase contrast")
    {
        Some([0.85, 0.85, 0.85])
    } else {
        None
    }
}

pub fn name_of(channel: u32) -> String {
    format!("Channel {}", channel + 1)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChannelSet {
    bits: u32,
}

impl ChannelSet {
    pub const NONE: Self = Self { bits: 0 };

    pub const ALL: Self = Self { bits: u32::MAX };

    pub fn of(channel: usize) -> Self {
        assert!(channel < BITS, "a channel set names a dataset channel");
        Self { bits: 1 << channel }
    }

    pub fn with(self, channel: usize) -> Self {
        self.union(Self::of(channel))
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
        }
    }

    pub fn contains(self, channel: usize) -> bool {
        channel < BITS && self.bits & (1 << channel) != 0
    }

    pub fn is_empty(self) -> bool {
        self.bits == 0
    }

    pub fn covers(self, channels: usize) -> bool {
        assert!(
            channels <= BITS,
            "a dataset holds at most {BITS} display channels"
        );
        (0..channels).all(|channel| self.contains(channel))
    }

    pub fn iter(self) -> impl Iterator<Item = usize> {
        (0..BITS).filter(move |channel| self.contains(*channel))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorTable {
    colors: Vec<[f32; 3]>,
}

impl ColorTable {
    pub const LIMIT: usize = 256;

    pub fn new(colors: Vec<[f32; 3]>) -> Self {
        assert!(
            (2..=Self::LIMIT).contains(&colors.len()),
            "a colour table holds two to {} colours",
            Self::LIMIT
        );
        assert!(
            colors
                .iter()
                .flatten()
                .all(|component| (0.0..=1.0).contains(component)),
            "a colour table entry is an srgb triple"
        );
        Self { colors }
    }

    pub fn colors(&self) -> &[[f32; 3]] {
        &self.colors
    }

    pub fn indices(&self) -> Intensity {
        let last = (self.colors.len() - 1) as f32;
        Intensity::new(-0.5, last + 0.5)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelInfo {
    name: String,
    tint: [f32; 3],
    statistics: Statistics,
    format: VoxelFormat,
    window: Option<Intensity>,
    no_data: Option<NoData>,
    color_table: Option<ColorTable>,
    histogram: Option<Arc<Histogram>>,
    illumination: Option<Illumination>,
    appearance: Option<Appearance>,
    censused: bool,
    color: bool,
}

impl ChannelInfo {
    pub fn new(
        name: impl Into<String>,
        tint: [f32; 3],
        statistics: Statistics,
        format: VoxelFormat,
    ) -> Self {
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        Self {
            name: name.into(),
            tint,
            statistics,
            format,
            window: None,
            no_data: None,
            color_table: None,
            histogram: None,
            illumination: None,
            appearance: None,
            censused: false,
            color: false,
        }
    }

    pub fn with_color(mut self) -> Self {
        self.color = true;
        self
    }

    pub fn is_color(&self) -> bool {
        self.color
    }

    pub fn measured(
        name: impl Into<String>,
        tint: [f32; 3],
        measured: Measured,
        format: VoxelFormat,
    ) -> Self {
        let labels = measured.labels();
        let (statistics, histogram) = measured.into_parts();
        let info = Self::new(name, tint, statistics, format);
        match labels {
            Some(labels) => info.with_label_domain(labels),
            None => info.with_histogram(histogram).censused(),
        }
    }

    fn censused(mut self) -> Self {
        self.censused = true;
        self
    }

    pub(crate) fn with_label_domain(mut self, labels: u32) -> Self {
        assert!(
            self.color_table.is_none() && self.window.is_none(),
            "a label domain shows the palette of its indices"
        );
        self.statistics = Statistics::labelled(labels);
        self.histogram = None;
        self.censused = false;
        self
    }

    pub fn labels(&self) -> Option<u32> {
        match &self.color_table {
            Some(color_table) => Some(color_table.colors().len() as u32 - 1),
            None => self.statistics.labels(),
        }
    }

    pub fn indexed(&self) -> bool {
        self.labels().is_some()
    }

    pub(crate) fn with_histogram(mut self, histogram: Histogram) -> Self {
        assert!(
            histogram.range().span() >= 0.0,
            "a channel histogram spans a non empty intensity"
        );
        self.histogram = Some(Arc::new(histogram));
        self
    }

    pub fn with_measured(self, measured: Measured) -> Self {
        self.with_histogram(measured.into_parts().1)
    }

    pub fn histogram(&self) -> Option<&Histogram> {
        self.histogram.as_deref()
    }

    pub fn histogram_shared(&self) -> Option<Arc<Histogram>> {
        self.histogram.clone()
    }

    pub fn with_window(mut self, window: Intensity) -> Self {
        assert!(
            window.span() > 0.0,
            "a channel display window spans a positive intensity"
        );
        assert!(
            self.color_table.is_none(),
            "an indexed channel shows its whole index domain"
        );
        self.window = Some(window);
        self
    }

    pub fn with_color_table(mut self, color_table: ColorTable) -> Self {
        assert!(
            self.window.is_none(),
            "an indexed channel shows its whole index domain"
        );
        self.statistics =
            Statistics::declared(color_table.indices(), VoxelSemantics::Label).with_background(0.0);
        self.color_table = Some(color_table);
        self.histogram = None;
        self
    }

    pub fn with_background(mut self, background: f32) -> Self {
        self.statistics = self.statistics.with_background(background);
        self
    }

    pub fn color_table(&self) -> Option<&ColorTable> {
        self.color_table.as_ref()
    }

    pub fn with_no_data(mut self, no_data: NoData) -> Self {
        assert_eq!(
            no_data.format(),
            self.format,
            "a channel no-data value holds the format of its volume"
        );
        self.no_data = no_data.declared();
        self
    }

    pub fn no_data(&self) -> Option<NoData> {
        self.no_data
    }

    pub fn fill(&self) -> NoData {
        self.no_data.unwrap_or_else(|| NoData::zero(self.format))
    }

    pub fn window(&self) -> Option<Intensity> {
        self.window
    }

    pub fn display(&self) -> Intensity {
        match &self.color_table {
            Some(color_table) => color_table.indices(),
            None => self
                .window
                .or_else(|| self.content())
                .unwrap_or(self.statistics.intensity()),
        }
    }

    pub fn with_illumination(mut self, illumination: Option<Illumination>) -> Self {
        self.illumination = illumination;
        self
    }

    pub fn illumination(&self) -> Option<Illumination> {
        self.illumination
    }

    pub fn with_appearance(mut self, appearance: Appearance) -> Self {
        self.appearance = Some(appearance);
        self
    }

    pub fn appearance(&self) -> Option<&Appearance> {
        self.appearance.as_ref()
    }

    pub(crate) fn prior(&self) -> Prior {
        if let Some(illumination) = self.illumination {
            return Prior::metadata(illumination);
        }
        match self.census() {
            Some(ramp) => Prior::census(ramp),
            None => Prior::assumed(),
        }
    }

    fn census(&self) -> Option<Ramp> {
        if !self.censused {
            return None;
        }
        let histogram = self.histogram.as_deref()?;
        let intensity = self.statistics.intensity();
        if intensity.span() <= 0.0 {
            return None;
        }
        let background = self.statistics.background();
        let span = intensity.span();
        let bright = span > 0.0
            && background > intensity.min() + 0.5 * span
            && histogram.above(background) < BRIGHT_SHARE;
        Some(if bright {
            Ramp::Descending
        } else {
            Ramp::Ascending
        })
    }

    pub fn ramp(&self) -> Ramp {
        self.prior().ramp()
    }

    fn content(&self) -> Option<Intensity> {
        let histogram = self.histogram.as_deref()?;
        let data = self.statistics.intensity();
        let background = self.statistics.background();
        let window = match self.ramp() {
            Ramp::Ascending => Intensity::new(background, histogram.ceiling(background, TRIM)),
            Ramp::Descending => Intensity::new(histogram.floor(background, TRIM), background),
        };
        let window = Intensity::new(
            window.min().clamp(data.min(), data.max()),
            window.max().clamp(data.min(), data.max()),
        );
        (window.span() > 0.0).then_some(window)
    }

    pub fn declared(
        name: impl Into<String>,
        tint: [f32; 3],
        intensity: Intensity,
        format: VoxelFormat,
    ) -> Self {
        Self::new(
            name,
            tint,
            Statistics::declared(intensity, VoxelSemantics::Scalar),
            format,
        )
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }

    pub fn with_tint(mut self, tint: [f32; 3]) -> Self {
        assert!(
            tint.iter().all(|component| (0.0..=1.0).contains(component)),
            "a channel tint is an srgb triple"
        );
        self.tint = tint;
        self
    }

    pub fn statistics(&self) -> Statistics {
        self.statistics
    }

    pub fn intensity(&self) -> Intensity {
        self.statistics.intensity()
    }

    pub fn semantics(&self) -> VoxelSemantics {
        self.statistics.semantics()
    }

    pub fn with_statistics(mut self, statistics: Statistics) -> Self {
        self.statistics = statistics;
        self
    }

    pub fn format(&self) -> VoxelFormat {
        self.format
    }

    pub fn digest(&self) -> u64 {
        let mut value = 0x6a09_e667_f3bc_c909u64;
        let mut mix = |word: u64| {
            value = (value ^ word)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        mix(self.name.len() as u64);
        for byte in self.name.as_bytes() {
            mix(u64::from(*byte));
        }
        for component in self.tint {
            mix(u64::from(component.to_bits()));
        }
        mix(self.statistics.digest());
        mix(u64::from(self.format.code()));
        match self.window {
            Some(window) => {
                mix(1);
                mix(u64::from(window.min().to_bits()));
                mix(u64::from(window.max().to_bits()));
            }
            None => mix(0),
        };
        match self.no_data {
            Some(no_data) => {
                mix(1);
                mix(u64::from(no_data.format().code()));
                mix(no_data.value().to_bits());
            }
            None => mix(0),
        };
        match &self.color_table {
            Some(table) => {
                mix(1);
                mix(table.colors().len() as u64);
                for color in table.colors() {
                    for component in color {
                        mix(u64::from(component.to_bits()));
                    }
                }
            }
            None => mix(0),
        };
        match &self.histogram {
            Some(histogram) => {
                mix(1);
                mix(histogram.digest());
            }
            None => mix(0),
        };
        match self.illumination {
            Some(Illumination::Fluorescence) => mix(1),
            Some(Illumination::Transmitted) => mix(2),
            None => mix(0),
        };
        match &self.appearance {
            Some(appearance) => {
                mix(1);
                match appearance.transfer() {
                    Some(transfer) => {
                        mix(1);
                        mix(transfer.digest());
                    }
                    None => mix(0),
                };
                mix(u64::from(appearance.opacity().to_bits()));
                mix(u64::from(appearance.enabled()));
            }
            None => mix(0),
        };
        mix(u64::from(self.censused));
        value ^ (value >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Statistics, VoxelData};

    #[test]
    fn sparse_bright_objects_expand_the_automatic_window() {
        let mut pixels = vec![100u16; 128 * 128];
        pixels[64 * 128 + 64] = 60_000;
        let measured = Statistics::census(&VoxelData::U16(pixels), None);
        let info = ChannelInfo::measured("Sparse", [0.25, 0.55, 1.0], measured, VoxelFormat::U16);
        assert_eq!(info.ramp(), Ramp::Ascending);
        let window = info.display();
        assert!(window.max() > 50_000.0, "{window:?}");
        assert!(window.min() < 200.0, "{window:?}");
    }

    #[test]
    fn known_dye_names_map_to_canonical_tints() {
        assert_eq!(tint_for_name("DAPI"), tint_for_name("dapi_60x"));
        assert_eq!(tint_for_name("Texas Red HYQ"), tint_for_name("tritc"));
        assert_eq!(tint_for_name("FITC"), tint_for_name("EGFP"));
        assert_ne!(tint_for_name("DAPI"), tint_for_name("FITC"));
        assert_eq!(tint_for_name("Unnamed"), None);
    }
}
