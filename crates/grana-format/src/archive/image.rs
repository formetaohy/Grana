use std::path::{Path, PathBuf};

use grana_base::sync::Cancel;
use grana_core::{
    Appearance, Calibration, ColorTable, Illumination, Intensity, Level, NoData, Orientation,
    VoxelData, VoxelFormat, VoxelSemantics,
};

pub struct Channel<'a> {
    pub name: &'a str,
    pub tint: [f32; 3],
    pub data: Intensity,
    pub window: Intensity,
    pub background: f32,
    pub color_table: Option<&'a ColorTable>,
    pub illumination: Option<Illumination>,
    pub appearance: Option<&'a Appearance>,
    pub no_data: NoData,
    pub semantics: VoxelSemantics,
}

#[derive(Clone, Copy)]
pub struct Block {
    pub level: usize,
    pub frame: u32,
    pub channel: usize,
    pub origin: [u32; 3],
    pub extent: [u32; 3],
}

impl Block {
    pub fn voxels(self) -> usize {
        (self.extent[0] as usize) * (self.extent[1] as usize) * (self.extent[2] as usize)
    }

    pub fn check(self, format: VoxelFormat, data: &VoxelData) {
        assert_eq!(
            data.format().union(format),
            Some(format),
            "an exported block widens the sample type"
        );
        assert_eq!(
            data.voxel_count(),
            self.voxels(),
            "an exported block covers every voxel of its extent"
        );
    }
}

pub type Filler<'a> = dyn Fn(Block) -> Result<VoxelData, String> + Send + Sync + 'a;

#[derive(Clone, Copy)]
pub enum Fill<'a> {
    EveryLevel(&'a Filler<'a>),
    FinestLevel(&'a Filler<'a>),
}

impl<'a> Fill<'a> {
    pub fn filler(self) -> &'a Filler<'a> {
        match self {
            Self::EveryLevel(filler) | Self::FinestLevel(filler) => filler,
        }
    }

    pub fn derived(self) -> bool {
        matches!(self, Self::FinestLevel(_))
    }
}

pub struct ImageSpec<'a> {
    pub name: &'a str,
    pub channels: &'a [Channel<'a>],
    pub levels: &'a [Level],
    pub placement: [f32; 3],
    pub frames: u32,
    pub interval: Option<f32>,
    pub sample: VoxelFormat,
    pub calibration: Calibration,
    pub orientations: [Option<Orientation>; 3],
    pub fill: Fill<'a>,
    pub cancel: &'a Cancel,
    pub progress: &'a mut dyn FnMut(usize, usize),
    pub sidecar: Option<(&'a str, &'a str)>,
    pub metadata: &'a [(&'a str, &'a str)],
}

impl ImageSpec<'_> {
    pub fn cancelled(&self) -> bool {
        self.cancel.cancelled()
    }

    pub fn check(&self) {
        assert!(
            !self.name.trim().is_empty(),
            "an exported image carries a name"
        );
        assert!(
            !self.channels.is_empty(),
            "an exported image carries at least one channel"
        );
        assert!(
            self.channels
                .iter()
                .all(|channel| !channel.name.trim().is_empty()),
            "an exported channel carries a name"
        );
        assert!(
            self.channels
                .iter()
                .all(|channel| channel.window.span() > 0.0),
            "an exported channel carries a display window with a positive span"
        );
        assert!(
            self.channels
                .iter()
                .all(|channel| channel.background.is_finite()
                    && channel.background >= channel.data.min()
                    && channel.background <= channel.data.max()),
            "an exported channel background lies inside its data range"
        );
        assert!(
            self.channels
                .iter()
                .all(|channel| channel.color_table.is_none() || self.sample == VoxelFormat::U8),
            "an indexed channel stores byte indices"
        );
        assert!(
            self.channels
                .iter()
                .all(|channel| channel.no_data.format() == self.sample),
            "an exported channel no-data value holds the format of its dataset"
        );
        let first = self.channels[0].no_data;
        assert!(
            self.channels
                .iter()
                .all(|channel| channel.no_data.same(first)),
            "every exported channel shares the fill value of its array"
        );
        assert!(
            !self.levels.is_empty(),
            "an exported image carries at least one resolution level"
        );
        assert!(
            self.frames > 0,
            "an exported image carries at least one frame"
        );
        assert!(
            self.interval
                .is_none_or(|interval| interval.is_finite() && interval > 0.0),
            "an exported image carries a positive frame interval"
        );
        assert!(
            self.frames == 1 || self.interval.is_some(),
            "an exported time series declares its frame interval"
        );
        assert!(
            self.placement.iter().all(|value| value.is_finite()),
            "an exported image is placed at a finite origin"
        );
        assert!(
            self.sidecar.is_none_or(|(name, _)| !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])),
            "an exported sidecar is a plain file name"
        );
    }
}

pub struct Written {
    path: PathBuf,
    name: String,
    channels: usize,
    frames: u32,
    levels: usize,
    bytes: u64,
    resumed: u64,
}

impl Written {
    pub fn new(
        path: PathBuf,
        name: String,
        channels: usize,
        frames: u32,
        levels: usize,
        bytes: u64,
    ) -> Self {
        Self {
            path,
            name,
            channels,
            frames,
            levels,
            bytes,
            resumed: 0,
        }
    }

    #[must_use]
    pub fn with_resumed(mut self, resumed: u64) -> Self {
        self.resumed = resumed;
        self
    }

    pub fn resumed(&self) -> u64 {
        self.resumed
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn levels(&self) -> usize {
        self.levels
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}
