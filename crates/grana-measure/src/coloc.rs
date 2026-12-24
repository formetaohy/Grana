use crate::column::{Column, Unit};
use crate::correlation::Pearson;

mod threshold;

pub const COLOC_BINS_MIN: usize = 32;
pub const COLOC_BINS_MAX: usize = 512;
pub(crate) const COLOC_PERMUTATIONS_DEFAULT: u32 = 200;
pub const COLOC_PERMUTATIONS_MAX: u32 = 2000;
pub(crate) const COLOC_BLOCK_DEFAULT: u32 = 3;
pub const COLOC_BLOCK_MAX: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColocPair {
    a: usize,
    b: usize,
}

impl ColocPair {
    pub fn new(a: usize, b: usize) -> Self {
        assert!(a != b, "a colocalization pair names two distinct channels");
        Self { a, b }
    }

    pub fn a(self) -> usize {
        self.a
    }

    pub fn b(self) -> usize {
        self.b
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColocThresholds {
    a: f64,
    b: f64,
}

impl ColocThresholds {
    pub fn new(a: f64, b: f64) -> Self {
        assert!(
            a.is_finite() && b.is_finite(),
            "colocalization thresholds are finite raw intensities"
        );
        Self { a, b }
    }

    pub fn a(self) -> f64 {
        self.a
    }

    pub fn b(self) -> f64 {
        self.b
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColocPrecision {
    #[default]
    Full,
    Balanced,
    Fast,
}

impl ColocPrecision {
    pub const ALL: [Self; 3] = [Self::Full, Self::Balanced, Self::Fast];

    pub fn index(self) -> u8 {
        match self {
            Self::Full => 0,
            Self::Balanced => 1,
            Self::Fast => 2,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Full resolution",
            Self::Balanced => "Balanced",
            Self::Fast => "Fast",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.name() == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColocSettings {
    permutations: u32,
    block: u32,
    precision: ColocPrecision,
}

impl ColocSettings {
    pub fn new(permutations: u32, block: u32) -> Self {
        assert!(
            (1..=COLOC_PERMUTATIONS_MAX).contains(&permutations),
            "a colocalization significance test runs between one and the maximum number of permutations"
        );
        assert!(
            (1..=COLOC_BLOCK_MAX).contains(&block),
            "a colocalization randomization block spans a supported number of voxels"
        );
        Self {
            permutations,
            block,
            precision: ColocPrecision::default(),
        }
    }

    pub fn with_precision(self, precision: ColocPrecision) -> Self {
        Self { precision, ..self }
    }

    pub fn permutations(self) -> u32 {
        self.permutations
    }

    pub fn block(self) -> u32 {
        self.block
    }

    pub fn precision(self) -> ColocPrecision {
        self.precision
    }
}

impl Default for ColocSettings {
    fn default() -> Self {
        Self::new(COLOC_PERMUTATIONS_DEFAULT, COLOC_BLOCK_DEFAULT)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColocSeriesInfo {
    level: usize,
    stride: u32,
    mask: Option<u64>,
    coverage: f32,
}

impl ColocSeriesInfo {
    pub fn new(level: usize, stride: u32, mask: Option<u64>, coverage: f32) -> Self {
        assert!(
            stride > 0,
            "a colocalization sample visits a positive stride"
        );
        assert!(
            coverage.is_finite() && (0.0..=1.0).contains(&coverage),
            "a colocalization scan covers a fraction of its region"
        );
        Self {
            level,
            stride,
            mask,
            coverage,
        }
    }

    pub fn level(self) -> usize {
        self.level
    }

    pub fn stride(self) -> u32 {
        self.stride
    }

    pub fn mask(self) -> Option<u64> {
        self.mask
    }

    pub fn coverage(self) -> f32 {
        self.coverage
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColocSignificance {
    p: f64,
    randomizations: u32,
}

impl ColocSignificance {
    pub fn new(p: f64, randomizations: u32) -> Self {
        assert!(
            p.is_finite() && (0.0..=1.0).contains(&p),
            "a permutation p value is a probability"
        );
        assert!(
            randomizations > 0,
            "a permutation test runs at least one randomization"
        );
        Self { p, randomizations }
    }

    pub fn p(self) -> f64 {
        self.p
    }

    pub fn randomizations(self) -> u32 {
        self.randomizations
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColocCost {
    voxels: u64,
    randomizations: u32,
    blocks: u64,
}

impl ColocCost {
    pub fn new(voxels: u64, randomizations: u32, blocks: u64) -> Self {
        assert!(
            voxels > 0,
            "a colocalization scan visits at least one voxel"
        );
        assert!(
            blocks > 0,
            "a colocalization randomization shuffles blocks of voxels"
        );
        assert!(
            (1..=COLOC_PERMUTATIONS_MAX).contains(&randomizations),
            "a colocalization significance test runs a supported number of permutations"
        );
        Self {
            voxels,
            randomizations,
            blocks,
        }
    }

    pub fn voxels(self) -> u64 {
        self.voxels
    }

    pub fn randomizations(self) -> u32 {
        self.randomizations
    }

    pub fn blocks(self) -> u64 {
        self.blocks
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColocSample {
    raw: f64,
    unit: f32,
}

impl ColocSample {
    pub fn new(raw: f64, unit: f32) -> Self {
        assert!(
            raw.is_finite(),
            "a colocalization sample reads a finite intensity"
        );
        assert!(
            unit.is_finite() && (0.0..=1.0).contains(&unit),
            "a colocalization sample lies inside its intensity window"
        );
        Self { raw, unit }
    }

    pub fn raw(self) -> f64 {
        self.raw
    }

    pub fn unit(self) -> f32 {
        self.unit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColocMoments {
    correlation: Pearson,
}

impl ColocMoments {
    pub fn new(voxels: u64, sums: [f64; 5]) -> Self {
        Self {
            correlation: Pearson::from_sums(voxels, sums),
        }
    }

    pub fn voxels(self) -> u64 {
        self.correlation.count()
    }

    pub fn sums(self) -> [f64; 5] {
        self.correlation.sums()
    }

    pub fn push(&mut self, a: f64, b: f64) {
        self.correlation.push(a, b);
    }

    pub fn merge(&mut self, other: &Self) {
        self.correlation.merge(&other.correlation);
    }

    fn pearson(self) -> Option<f64> {
        self.correlation.value()
    }

    fn overlap(self) -> Option<f64> {
        let [_, _, sum_aa, sum_bb, sum_ab] = self.correlation.sums();
        let mass = sum_aa * sum_bb;
        if mass <= 0.0 {
            return None;
        }
        Some((sum_ab / mass.sqrt()).clamp(0.0, 1.0))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColocRanks {
    spearman: Option<f64>,
    icq: Option<f64>,
}

impl ColocRanks {
    pub fn new(spearman: Option<f64>, icq: Option<f64>) -> Self {
        let (spearman, icq) = checked_ranks(spearman, icq);
        Self { spearman, icq }
    }

    pub fn spearman(self) -> Option<f64> {
        self.spearman
    }

    pub fn icq(self) -> Option<f64> {
        self.icq
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColocStatistics {
    voxels: u64,
    pearson: Option<f64>,
    pearson_threshold: Option<f64>,
    overlap: Option<f64>,
    spearman: Option<f64>,
    icq: Option<f64>,
    manders: [Option<f64>; 2],
    manders_coloc2: [Option<f64>; 2],
    significance: Option<ColocSignificance>,
}

impl ColocStatistics {
    pub fn voxels(self) -> u64 {
        self.voxels
    }

    pub fn pearson(self) -> Option<f64> {
        self.pearson
    }

    pub fn pearson_threshold(self) -> Option<f64> {
        self.pearson_threshold
    }

    pub fn overlap(self) -> Option<f64> {
        self.overlap
    }

    pub fn spearman(self) -> Option<f64> {
        self.spearman
    }

    pub fn icq(self) -> Option<f64> {
        self.icq
    }

    pub fn manders(self) -> [Option<f64>; 2] {
        self.manders
    }

    pub fn manders_coloc2(self) -> [Option<f64>; 2] {
        self.manders_coloc2
    }

    pub fn significance(self) -> Option<ColocSignificance> {
        self.significance
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColocCell {
    cell: u32,
    count: u64,
}

impl ColocCell {
    pub fn new(cell: u32, count: u64) -> Self {
        assert!(count > 0, "a joint histogram cell counts a voxel");
        Self { cell, count }
    }

    pub fn cell(self) -> u32 {
        self.cell
    }

    pub fn count(self) -> u64 {
        self.count
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColocJoint {
    bins: usize,
    frames: Vec<Vec<ColocCell>>,
    total: Vec<u64>,
}

impl ColocJoint {
    pub fn new(bins: usize, frames: Vec<Vec<ColocCell>>) -> Self {
        Self::checked(bins, frames).expect("a joint histogram scatters every sampled voxel")
    }

    pub fn checked(bins: usize, frames: Vec<Vec<ColocCell>>) -> Option<Self> {
        if !(COLOC_BINS_MIN..=COLOC_BINS_MAX).contains(&bins) || frames.is_empty() {
            return None;
        }
        let cells = bins * bins;
        let mut total = vec![0u64; cells];
        for frame in &frames {
            let mut previous = None;
            for cell in frame {
                let index = cell.cell() as usize;
                if index >= cells || previous.is_some_and(|previous| index <= previous) {
                    return None;
                }
                previous = Some(index);
                total[index] += cell.count();
            }
        }
        Some(Self {
            bins,
            frames,
            total,
        })
    }

    pub fn bins(&self) -> usize {
        self.bins
    }

    pub fn frames(&self) -> &[Vec<ColocCell>] {
        &self.frames
    }

    pub fn frame(&self, time: u32) -> Option<&[ColocCell]> {
        self.frames.get(time as usize).map(Vec::as_slice)
    }

    pub fn total(&self) -> &[u64] {
        &self.total
    }

    pub fn cells(&self) -> Vec<ColocCell> {
        self.total
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(cell, count)| {
                ColocCell::new(
                    u32::try_from(cell).expect("a joint histogram grid fits the u32 range"),
                    *count,
                )
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColocFrame {
    moments: ColocMoments,
    raw: ColocMoments,
    a_by_b: Vec<f64>,
    b_by_a: Vec<f64>,
    ranks: ColocRanks,
}

impl ColocFrame {
    pub fn new(bins: usize) -> Self {
        assert!(bins > 0, "a colocalization frame holds intensity bins");
        Self {
            moments: ColocMoments::default(),
            raw: ColocMoments::default(),
            a_by_b: vec![0.0; bins],
            b_by_a: vec![0.0; bins],
            ranks: ColocRanks::default(),
        }
    }

    pub fn from_parts(
        moments: ColocMoments,
        raw: ColocMoments,
        a_by_b: Vec<f64>,
        b_by_a: Vec<f64>,
    ) -> Self {
        assert!(
            !a_by_b.is_empty() && a_by_b.len() == b_by_a.len(),
            "a colocalization frame carries one sum per intensity bin and channel"
        );
        assert!(
            moments.voxels() == raw.voxels(),
            "a colocalization frame counts its voxels in both intensity spaces"
        );
        Self {
            moments,
            raw,
            a_by_b,
            b_by_a,
            ranks: ColocRanks::default(),
        }
    }

    pub fn ranks(&self) -> ColocRanks {
        self.ranks
    }

    pub fn spearman(&self) -> Option<f64> {
        self.ranks.spearman()
    }

    pub fn icq(&self) -> Option<f64> {
        self.ranks.icq()
    }

    pub fn set_ranks(&mut self, ranks: ColocRanks) {
        self.ranks = ranks;
    }

    pub fn finish_ranks(&mut self, pairs: &[(f64, f64)]) {
        assert_eq!(
            pairs.len() as u64,
            self.raw.voxels(),
            "ranked pairs count the voxels of their frame"
        );
        self.ranks = ranks_of(self.raw, pairs);
    }

    pub fn bins(&self) -> usize {
        self.a_by_b.len()
    }

    pub fn moments(&self) -> ColocMoments {
        self.moments
    }

    pub fn raw(&self) -> ColocMoments {
        self.raw
    }

    pub fn a_by_b(&self) -> &[f64] {
        &self.a_by_b
    }

    pub fn b_by_a(&self) -> &[f64] {
        &self.b_by_a
    }

    pub fn push(&mut self, a: ColocSample, b: ColocSample) {
        let bins = self.bins();
        let bin_a = bin(a.unit(), bins);
        let bin_b = bin(b.unit(), bins);
        self.moments.push(f64::from(a.unit()), f64::from(b.unit()));
        self.raw.push(a.raw(), b.raw());
        self.a_by_b[bin_b] += a.raw();
        self.b_by_a[bin_a] += b.raw();
    }

    pub fn merge(&mut self, other: &Self) {
        assert!(
            self.bins() == other.bins(),
            "colocalization frames merge at one bin resolution"
        );
        self.ranks = ColocRanks::default();
        self.moments.merge(&other.moments);
        self.raw.merge(&other.raw);
        for (target, source) in self.a_by_b.iter_mut().zip(&other.a_by_b) {
            *target += source;
        }
        for (target, source) in self.b_by_a.iter_mut().zip(&other.b_by_a) {
            *target += source;
        }
    }
}

impl Default for ColocFrame {
    fn default() -> Self {
        Self::new(1)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColocSeries {
    pair: ColocPair,
    info: ColocSeriesInfo,
    bins: usize,
    frames: Vec<ColocFrame>,
    joint: ColocJoint,
    total: ColocFrame,
    frame_pairs: Vec<Vec<(f32, f32)>>,
    total_pairs: Vec<(f32, f32)>,
    ranges: [[f32; 2]; 2],
    significance: Option<ColocSignificance>,
    costes: Option<ColocThresholds>,
    cost: ColocCost,
}

pub struct ColocSeriesParts {
    pub pair: ColocPair,
    pub info: ColocSeriesInfo,
    pub bins: usize,
    pub frames: Vec<ColocFrame>,
    pub joint: ColocJoint,
    pub frame_pairs: Vec<Vec<(f32, f32)>>,
    pub ranges: [[f32; 2]; 2],
    pub significance: Option<ColocSignificance>,
    pub cost: ColocCost,
    pub ranks: ColocRanks,
}

impl ColocSeries {
    pub fn from_parts(parts: ColocSeriesParts) -> Self {
        let ColocSeriesParts {
            pair,
            info,
            bins,
            frames,
            joint,
            frame_pairs,
            ranges,
            significance,
            cost,
            ranks,
        } = parts;
        assert!(!frames.is_empty(), "a colocalization series covers a frame");
        assert!(
            (COLOC_BINS_MIN..=COLOC_BINS_MAX).contains(&bins),
            "a colocalization series bins intensities within the supported range"
        );
        assert!(
            joint.bins() == bins && joint.frames().len() == frames.len(),
            "a colocalization series scatters the square scatter grid per frame"
        );
        assert!(
            frame_pairs.len() == frames.len()
                && frame_pairs
                    .iter()
                    .zip(&frames)
                    .all(|(pairs, frame)| pairs.len() as u64 == frame.raw().voxels()),
            "each frame carries its exact raw intensity pairs"
        );
        for (frame, cells) in frames.iter().zip(joint.frames()) {
            assert_eq!(
                cells.iter().map(|cell| cell.count()).sum::<u64>(),
                frame.moments().voxels(),
                "a joint frame scatters every sampled voxel of its frame"
            );
        }
        let mut total = ColocFrame::new(bins);
        for frame in &frames {
            total.merge(frame);
        }
        total.set_ranks(ranks);
        let voxels = total.moments().voxels();
        assert!(
            voxels > 0 && cost.voxels() == voxels,
            "a colocalization series covers its measured voxels"
        );
        if let Some(significance) = significance {
            assert_eq!(
                significance.randomizations(),
                cost.randomizations(),
                "a colocalization cost counts the randomizations of its significance test"
            );
        }
        let total_pairs: Vec<(f32, f32)> = frame_pairs.iter().flatten().copied().collect();
        let costes = threshold::costes(&total_pairs);
        Self {
            pair,
            info,
            bins,
            frames,
            joint,
            total,
            frame_pairs,
            total_pairs,
            ranges,
            significance,
            costes,
            cost,
        }
    }

    pub fn pair(&self) -> ColocPair {
        self.pair
    }

    pub fn info(&self) -> ColocSeriesInfo {
        self.info
    }

    pub fn level(&self) -> usize {
        self.info.level()
    }

    pub fn stride(&self) -> u32 {
        self.info.stride()
    }

    pub fn coverage(&self) -> f32 {
        self.info.coverage()
    }

    pub fn mask(&self) -> Option<u64> {
        self.info.mask()
    }

    pub fn bins(&self) -> usize {
        self.bins
    }

    pub fn frames(&self) -> &[ColocFrame] {
        &self.frames
    }

    pub fn frame(&self, time: u32) -> Option<&ColocFrame> {
        self.frames.get(time as usize)
    }

    pub fn joint(&self) -> &ColocJoint {
        &self.joint
    }

    pub fn total(&self) -> &ColocFrame {
        &self.total
    }

    pub fn ranges(&self) -> [[f32; 2]; 2] {
        self.ranges
    }

    pub fn raw_frame_pairs(&self) -> &[Vec<(f32, f32)>] {
        &self.frame_pairs
    }

    pub fn unit_thresholds(&self, thresholds: ColocThresholds) -> [f32; 2] {
        let values = [thresholds.a(), thresholds.b()];
        std::array::from_fn(|axis| {
            let [min, span] = self.ranges[axis];
            if span > 0.0 {
                (((values[axis] - f64::from(min)) / f64::from(span)) as f32).clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
    }

    pub fn significance(&self) -> Option<ColocSignificance> {
        self.significance
    }

    pub fn costes(&self) -> Option<ColocThresholds> {
        self.costes
    }

    pub fn cost(&self) -> ColocCost {
        self.cost
    }

    pub fn statistics(&self, thresholds: ColocThresholds) -> ColocStatistics {
        statistics_for(
            &self.total_pairs,
            thresholds,
            self.total.ranks(),
            self.significance,
        )
    }

    pub fn frame_statistics(
        &self,
        time: u32,
        thresholds: ColocThresholds,
    ) -> Option<ColocStatistics> {
        let pairs = self.frame_pairs.get(time as usize)?;
        let ranks = self.frame(time).map_or_default(ColocFrame::ranks);
        Some(statistics_for(pairs, thresholds, ranks, None))
    }

    pub fn otsu(&self) -> ColocThresholds {
        threshold::otsu(&self.total_pairs)
    }

    pub fn csv(&self, thresholds: ColocThresholds) -> String {
        let mut text = crate::csv::line(&[
            "scope",
            "frame",
            "level",
            "stride",
            "voxels",
            "threshold_a",
            "threshold_b",
            "pearson",
            "pearson_threshold",
            "overlap",
            "spearman",
            "icq",
            "manders_a",
            "manders_b",
            "manders_coloc2_a",
            "manders_coloc2_b",
            "p",
            "randomizations",
        ]);
        let mut rows = vec![(
            "series".to_string(),
            String::new(),
            self.statistics(thresholds),
        )];
        for (time, _) in self.frames.iter().enumerate() {
            if let Some(stats) = self.frame_statistics(time as u32, thresholds) {
                rows.push(("frame".to_string(), time.to_string(), stats));
            }
        }
        let randomizations = self
            .significance
            .map(|significance| significance.randomizations().to_string())
            .unwrap_or_default();
        for (scope, frame, statistics) in rows {
            let p = statistics
                .significance
                .map(|significance| format!("{:.6}", significance.p()))
                .unwrap_or_default();
            let voxels = statistics.voxels().to_string();
            let threshold_a = format!("{}", thresholds.a());
            let threshold_b = format!("{}", thresholds.b());
            let pearson = option(statistics.pearson());
            let pearson_threshold = option(statistics.pearson_threshold());
            let overlap = option(statistics.overlap());
            let spearman = option(statistics.spearman());
            let icq = option(statistics.icq());
            let manders = statistics.manders();
            let first = option(manders[0]);
            let second = option(manders[1]);
            let coloc2 = statistics.manders_coloc2();
            let c1 = option(coloc2[0]);
            let c2 = option(coloc2[1]);
            text.push_str(&crate::csv::line(&[
                &scope,
                &frame,
                &self.level().to_string(),
                &self.stride().to_string(),
                &voxels,
                &threshold_a,
                &threshold_b,
                &pearson,
                &pearson_threshold,
                &overlap,
                &spearman,
                &icq,
                &first,
                &second,
                &c1,
                &c2,
                &p,
                &randomizations,
            ]));
        }
        text
    }
}

fn pearson_of(pairs: &[(f32, f32)]) -> Option<f64> {
    let mut acc = Pearson::default();
    for &(a, b) in pairs {
        acc.push(f64::from(a), f64::from(b));
    }
    acc.value()
}

fn statistics_for(
    pairs: &[(f32, f32)],
    thresholds: ColocThresholds,
    ranks: ColocRanks,
    significance: Option<ColocSignificance>,
) -> ColocStatistics {
    let ta = thresholds.a();
    let tb = thresholds.b();
    let mut all = Pearson::default();
    let mut both = Pearson::default();
    let mut sum_a_both = 0.0f64;
    let mut sum_b_both = 0.0f64;
    let mut sum_a_when_b = 0.0f64;
    let mut sum_b_when_a = 0.0f64;
    for &(a, b) in pairs {
        let (a, b) = (f64::from(a), f64::from(b));
        all.push(a, b);
        if b >= tb {
            sum_a_when_b += a;
        }
        if a >= ta {
            sum_b_when_a += b;
        }
        if a >= ta && b >= tb {
            both.push(a, b);
            sum_a_both += a;
            sum_b_both += b;
        }
    }
    let [a_mass, b_mass, sum_aa, sum_bb, sum_ab] = all.sums();
    let overlap_mass = sum_aa * sum_bb;
    ColocStatistics {
        voxels: pairs.len() as u64,
        pearson: all.value(),
        pearson_threshold: both.value(),
        overlap: (overlap_mass > 0.0).then(|| (sum_ab / overlap_mass.sqrt()).clamp(0.0, 1.0)),
        spearman: ranks.spearman(),
        icq: ranks.icq(),
        manders: [
            (a_mass > 0.0).then(|| (sum_a_both / a_mass).clamp(0.0, 1.0)),
            (b_mass > 0.0).then(|| (sum_b_both / b_mass).clamp(0.0, 1.0)),
        ],
        manders_coloc2: [
            (a_mass > 0.0).then(|| (sum_a_when_b / a_mass).clamp(0.0, 1.0)),
            (b_mass > 0.0).then(|| (sum_b_when_a / b_mass).clamp(0.0, 1.0)),
        ],
        significance,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColocMetric {
    Pearson,
    Overlap,
    Spearman,
    Icq,
}

impl ColocMetric {
    pub const ALL: [Self; 4] = [Self::Pearson, Self::Overlap, Self::Spearman, Self::Icq];

    pub fn index(self) -> u8 {
        match self {
            Self::Pearson => 0,
            Self::Overlap => 1,
            Self::Spearman => 2,
            Self::Icq => 3,
        }
    }

    pub fn from_index(index: u8) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Pearson => "pearson",
            Self::Overlap => "overlap",
            Self::Spearman => "spearman",
            Self::Icq => "icq",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pearson => "Pearson",
            Self::Overlap => "Overlap",
            Self::Spearman => "Spearman",
            Self::Icq => "ICQ",
        }
    }

    pub fn column(self, pair: ColocPair, channels: &[String], keys: &[String]) -> Column {
        let a = channels
            .get(pair.a())
            .map_or_else(|| pair.a().to_string(), Clone::clone);
        let b = channels
            .get(pair.b())
            .map_or_else(|| pair.b().to_string(), Clone::clone);
        let keys = (keys.get(pair.a()), keys.get(pair.b()));
        let key = format!(
            "{}_{}_{}",
            self.name(),
            keys.0.map_or("a", String::as_str),
            keys.1.map_or("b", String::as_str)
        );
        Column::new(format!("{} {a}/{b}", self.label()), key, Unit::Count, 3)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObjectColocValue {
    moments: ColocMoments,
    ranks: ColocRanks,
}

impl ObjectColocValue {
    pub fn new(voxels: u64, sums: [f64; 5]) -> Self {
        Self {
            moments: ColocMoments::new(voxels, sums),
            ranks: ColocRanks::default(),
        }
    }

    pub fn spearman(self) -> Option<f64> {
        self.ranks.spearman()
    }

    pub fn icq(self) -> Option<f64> {
        self.ranks.icq()
    }

    pub fn set_ranks(&mut self, ranks: ColocRanks) {
        self.ranks = ranks;
    }

    pub fn finish_ranks(&mut self, pairs: &[(f64, f64)]) {
        assert_eq!(
            pairs.len() as u64,
            self.moments.voxels(),
            "ranked pairs count the voxels of their object"
        );
        self.ranks = ranks_of(self.moments, pairs);
    }

    pub fn voxels(self) -> u64 {
        self.moments.voxels()
    }

    pub fn sums(self) -> [f64; 5] {
        self.moments.sums()
    }

    pub fn push(&mut self, a: f64, b: f64) {
        self.moments.push(a, b);
    }

    pub fn merge(&mut self, other: &Self) {
        self.moments.merge(&other.moments);
    }

    pub fn metric(self, metric: ColocMetric) -> Option<f64> {
        match metric {
            ColocMetric::Pearson => self.moments.pearson(),
            ColocMetric::Overlap => self.moments.overlap(),
            ColocMetric::Spearman => self.ranks.spearman(),
            ColocMetric::Icq => self.ranks.icq(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectColoc {
    pair: ColocPair,
    level: usize,
    frames: Vec<Vec<ObjectColocValue>>,
}

impl ObjectColoc {
    pub fn new(pair: ColocPair, level: usize, frames: Vec<Vec<ObjectColocValue>>) -> Self {
        assert!(
            !frames.is_empty(),
            "an object colocalization covers at least one frame"
        );
        Self {
            pair,
            level,
            frames,
        }
    }

    pub fn pair(&self) -> ColocPair {
        self.pair
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn frames(&self) -> &[Vec<ObjectColocValue>] {
        &self.frames
    }

    pub fn objects(&self, time: u32) -> Option<&[ObjectColocValue]> {
        self.frames.get(time as usize).map(Vec::as_slice)
    }

    pub fn value(&self, time: u32, object: usize) -> Option<ObjectColocValue> {
        self.objects(time)?.get(object).copied()
    }

    pub fn metric(&self, time: u32, object: usize, metric: ColocMetric) -> Option<f64> {
        self.value(time, object)?.metric(metric)
    }
}

fn bin(unit: f32, bins: usize) -> usize {
    ((unit.clamp(0.0, 1.0) * bins as f32) as usize).min(bins - 1)
}

fn option(value: Option<f64>) -> String {
    value.map_or_else(String::new, |value| format!("{value:.6}"))
}

fn checked_ranks(spearman: Option<f64>, icq: Option<f64>) -> (Option<f64>, Option<f64>) {
    assert!(
        spearman.is_none_or(|value| value.is_finite() && (-1.0..=1.0).contains(&value)),
        "a spearman rank correlation lies between -1 and 1"
    );
    assert!(
        icq.is_none_or(|value| value.is_finite() && (-0.5..=0.5).contains(&value)),
        "an intensity correlation quotient lies between -0.5 and 0.5"
    );
    (spearman, icq)
}

fn ranks_of(moments: ColocMoments, pairs: &[(f64, f64)]) -> ColocRanks {
    assert!(
        pairs
            .iter()
            .all(|(first, second)| first.is_finite() && second.is_finite()),
        "ranked samples are finite intensities"
    );
    if pairs.is_empty() {
        return ColocRanks::default();
    }
    let voxels = moments.voxels() as f64;
    let [sum_a, sum_b, ..] = moments.sums();
    rank_statistics(pairs, [sum_a / voxels, sum_b / voxels])
}

fn rank_statistics(pairs: &[(f64, f64)], means: [f64; 2]) -> ColocRanks {
    let count = pairs.len();
    let value = |index: usize, axis: usize| {
        if axis == 0 {
            pairs[index].0
        } else {
            pairs[index].1
        }
    };
    let mut ranked: [Vec<f64>; 2] = [vec![0.0; count], vec![0.0; count]];
    for (axis, ranks) in ranked.iter_mut().enumerate() {
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_unstable_by(|&left, &right| value(left, axis).total_cmp(&value(right, axis)));
        let mut start = 0usize;
        while start < count {
            let mut end = start + 1;
            while end < count && value(order[end], axis) == value(order[start], axis) {
                end += 1;
            }
            let midrank = (start + end - 1) as f64 / 2.0 + 1.0;
            for &index in &order[start..end] {
                ranks[index] = midrank;
            }
            start = end;
        }
    }
    let mut correlation = Pearson::default();
    for index in 0..count {
        correlation.push(ranked[0][index], ranked[1][index]);
    }
    let positive = pairs
        .iter()
        .filter(|(first, second)| (first - means[0]) * (second - means[1]) > 0.0)
        .count();
    ColocRanks::new(
        correlation.value(),
        Some(positive as f64 / count as f64 - 0.5),
    )
}
