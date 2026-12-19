pub const DISTANCE_BIN_LIMIT: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistanceSide {
    Inside,
    Outside,
}

impl DistanceSide {
    pub fn key(self) -> &'static str {
        match self {
            Self::Inside => "inside",
            Self::Outside => "outside",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistanceStat {
    voxels: u64,
    mean: f64,
    deviation: f64,
}

impl DistanceStat {
    pub const EMPTY: Self = Self {
        voxels: 0,
        mean: 0.0,
        deviation: 0.0,
    };

    pub fn new(voxels: u64, mean: f64, deviation: f64) -> Self {
        assert!(
            mean.is_finite() && deviation.is_finite() && deviation >= 0.0,
            "a distance statistic holds a finite mean and non-negative deviation"
        );
        assert!(
            voxels > 0 || (mean == 0.0 && deviation == 0.0),
            "an empty distance bin carries no intensity"
        );
        Self {
            voxels,
            mean,
            deviation,
        }
    }

    pub fn voxels(self) -> u64 {
        self.voxels
    }

    pub fn mean(self) -> f64 {
        self.mean
    }

    pub fn deviation(self) -> f64 {
        self.deviation
    }

    pub fn is_empty(self) -> bool {
        self.voxels == 0
    }

    fn valid(self) -> bool {
        self.mean.is_finite()
            && self.deviation.is_finite()
            && self.deviation >= 0.0
            && (self.voxels > 0 || (self.mean == 0.0 && self.deviation == 0.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DistanceBin {
    stats: Vec<DistanceStat>,
}

impl DistanceBin {
    pub fn new(stats: Vec<DistanceStat>) -> Self {
        assert!(!stats.is_empty(), "a distance bin measures a channel");
        Self { stats }
    }

    pub fn stats(&self) -> &[DistanceStat] {
        &self.stats
    }

    pub fn stat(&self, channel: usize) -> Option<DistanceStat> {
        self.stats.get(channel).copied()
    }

    pub fn voxels(&self) -> u64 {
        self.stats
            .iter()
            .map(|stat| stat.voxels())
            .max()
            .unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DistanceProfile {
    bin_width: f32,
    names: Vec<String>,
    inside: Vec<DistanceBin>,
    outside: Vec<DistanceBin>,
}

impl DistanceProfile {
    pub fn try_new(
        bin_width: f32,
        names: Vec<String>,
        inside: Vec<DistanceBin>,
        outside: Vec<DistanceBin>,
    ) -> Option<Self> {
        if !(bin_width.is_finite() && bin_width > 0.0) {
            return None;
        }
        if names.is_empty() || names.iter().any(|name| name.trim().is_empty()) {
            return None;
        }
        if inside.is_empty()
            || outside.is_empty()
            || inside.len() > DISTANCE_BIN_LIMIT
            || outside.len() > DISTANCE_BIN_LIMIT
        {
            return None;
        }
        let bins = inside.iter().chain(&outside);
        if bins
            .clone()
            .any(|bin| bin.stats.len() != names.len() || bin.stats.iter().any(|stat| !stat.valid()))
        {
            return None;
        }
        if inside
            .iter()
            .flat_map(|bin| &bin.stats)
            .all(|stat| stat.voxels() == 0)
        {
            return None;
        }
        Some(Self {
            bin_width,
            names,
            inside,
            outside,
        })
    }

    pub fn new(
        bin_width: f32,
        names: Vec<String>,
        inside: Vec<DistanceBin>,
        outside: Vec<DistanceBin>,
    ) -> Self {
        Self::try_new(bin_width, names, inside, outside)
            .expect("a distance profile carries ordered bins with finite statistics")
    }

    pub fn bin_width(&self) -> f32 {
        self.bin_width
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn inside(&self) -> &[DistanceBin] {
        &self.inside
    }

    pub fn outside(&self) -> &[DistanceBin] {
        &self.outside
    }

    pub fn bins(&self, side: DistanceSide) -> &[DistanceBin] {
        match side {
            DistanceSide::Inside => &self.inside,
            DistanceSide::Outside => &self.outside,
        }
    }

    pub fn bin_count(&self, side: DistanceSide) -> usize {
        self.bins(side).len()
    }

    pub fn reach(&self, side: DistanceSide) -> f32 {
        self.bin_count(side) as f32 * self.bin_width
    }

    pub fn range(&self, side: DistanceSide, bin: usize) -> Option<(f32, f32)> {
        if bin >= self.bin_count(side) {
            return None;
        }
        let start = bin as f32 * self.bin_width;
        Some((start, start + self.bin_width))
    }

    pub fn stat(&self, side: DistanceSide, bin: usize, channel: usize) -> Option<DistanceStat> {
        self.bins(side).get(bin)?.stat(channel)
    }

    pub fn voxels(&self, side: DistanceSide) -> u64 {
        self.bins(side)
            .iter()
            .flat_map(|bin| &bin.stats)
            .map(|stat| stat.voxels())
            .max()
            .unwrap_or(0)
    }

    pub fn channel_range(&self, channel: usize) -> Option<(f32, f32)> {
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        for bin in self.inside.iter().chain(&self.outside) {
            let Some(stat) = bin.stat(channel).filter(|stat| !stat.is_empty()) else {
                continue;
            };
            let mean = stat.mean() as f32;
            let deviation = stat.deviation() as f32;
            low = low.min(mean - deviation);
            high = high.max(mean + deviation);
        }
        (low <= high).then_some((low, high))
    }

    pub fn scaled(&self, factor: f32) -> Self {
        assert!(
            factor.is_finite() && factor > 0.0,
            "a distance profile scales by a positive factor"
        );
        Self {
            bin_width: self.bin_width * factor,
            names: self.names.clone(),
            inside: self.inside.clone(),
            outside: self.outside.clone(),
        }
    }
}
