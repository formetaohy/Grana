use std::any::Any;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use glam::Vec3;
use grana_codec::{Decoder, Encoder, FAULT_VALUE, Fault};
use grana_geometry::{Bounds, Decode, Payload, Reframe};
use grana_store::{Error, SpillStore, SpilledWriter, StoreId, Stored};

use grana_volume::{Basis, Extent, Level, Stretch};

use crate::intensity::{AccumulatorParts, SampleAccumulator};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BasinParts {
    pub reach: u32,
    pub voxels: u64,
    pub sum: [f64; 3],
    pub low: [u32; 3],
    pub high: [u32; 3],
    pub contact: Option<u32>,
    pub seed: Option<u32>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Basin {
    reach: u32,
    voxels: u64,
    sum: [f64; 3],
    low: [u32; 3],
    high: [u32; 3],
    contact: Option<u32>,
    seed: Option<u32>,
    truncated: bool,
}

impl Basin {
    pub fn new(parts: BasinParts) -> Self {
        let BasinParts {
            reach,
            voxels,
            sum,
            low,
            high,
            contact,
            seed,
            truncated,
        } = parts;
        Self {
            reach,
            voxels,
            sum,
            low,
            high,
            contact,
            seed,
            truncated,
        }
    }

    pub fn reach(self) -> u32 {
        self.reach
    }

    pub fn voxels(self) -> u64 {
        self.voxels
    }

    pub fn sum(self) -> [f64; 3] {
        self.sum
    }

    pub fn low(self) -> [u32; 3] {
        self.low
    }

    pub fn high(self) -> [u32; 3] {
        self.high
    }

    pub fn contact(self) -> Option<u32> {
        self.contact
    }

    pub fn seed(self) -> Option<u32> {
        self.seed
    }

    pub fn truncated(self) -> bool {
        self.truncated
    }

    pub fn absorb(&mut self, other: Self) {
        self.reach = self.reach.max(other.reach);
        self.voxels += other.voxels;
        for axis in 0..3 {
            self.sum[axis] += other.sum[axis];
            self.low[axis] = self.low[axis].min(other.low[axis]);
            self.high[axis] = self.high[axis].max(other.high[axis]);
        }
        if self.contact.is_none() {
            self.contact = other.contact;
        }
        if let Some(seed) = other.seed {
            self.seed = Some(self.seed.map_or(seed, |current| current.min(seed)));
        }
        self.truncated |= other.truncated;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seam {
    left: u32,
    right: u32,
    saddle: u32,
}

impl Seam {
    pub fn new(left: u32, right: u32, saddle: u32) -> Self {
        assert!(left != right, "a seam joins two watershed basins");
        Self {
            left: left.min(right),
            right: left.max(right),
            saddle,
        }
    }

    pub fn left(self) -> u32 {
        self.left
    }

    pub fn right(self) -> u32 {
        self.right
    }

    pub fn saddle(self) -> u32 {
        self.saddle
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TopologyInfo {
    resolution: usize,
    channels: usize,
    detection: usize,
    placement: Level,
    span: f32,
    minimum: f32,
    seeds: usize,
}

impl TopologyInfo {
    pub fn new(resolution: usize, channels: usize, detection: usize, placement: Level) -> Self {
        assert!(channels > 0, "a surface measures at least one channel");
        assert!(
            detection < channels,
            "the detection channel is one of the measured channels"
        );
        Self {
            resolution,
            channels,
            detection,
            placement,
            span: 0.0,
            minimum: 0.0,
            seeds: 0,
        }
    }

    pub fn with_sampling(mut self, span: f32, minimum: f32, seeds: usize) -> Self {
        assert!(
            span.is_finite() && span >= 0.0,
            "a surface intensity span is a non negative range"
        );
        assert!(
            minimum.is_finite(),
            "a surface intensity minimum is a raw intensity"
        );
        self.span = span;
        self.minimum = minimum;
        self.seeds = seeds;
        self
    }

    pub fn resolution(self) -> usize {
        self.resolution
    }

    pub fn channels(self) -> usize {
        self.channels
    }

    pub fn detection(self) -> usize {
        self.detection
    }

    pub fn placement(self) -> Level {
        self.placement
    }

    pub fn span(self) -> f32 {
        self.span
    }

    pub fn minimum(self) -> f32 {
        self.minimum
    }

    pub fn seeds(self) -> usize {
        self.seeds
    }

    pub(crate) fn shares_detection(self, other: Self) -> bool {
        self.resolution == other.resolution
            && self.channels == other.channels
            && self.detection == other.detection
            && self.placement == other.placement
            && self.span == other.span
            && self.minimum == other.minimum
    }

    pub fn rebased(self, shift: [f32; 3]) -> Self {
        Self {
            placement: self.placement.shifted(shift),
            ..self
        }
    }

    pub fn scaled(self, stretch: Stretch) -> Self {
        Self::new(
            self.resolution,
            self.channels,
            self.detection,
            self.placement.rescaled(stretch),
        )
        .with_sampling(self.span, self.minimum, self.seeds)
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SurfacePatches {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    basins: Vec<u32>,
}

impl SurfacePatches {
    pub fn new(
        positions: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
        triangles: Vec<[u32; 3]>,
        basins: Vec<u32>,
    ) -> Self {
        assert_eq!(
            positions.len(),
            normals.len(),
            "every surface vertex carries a normal"
        );
        assert_eq!(
            triangles.len(),
            basins.len(),
            "every surface triangle names a watershed basin"
        );
        assert!(
            positions
                .iter()
                .chain(normals.iter())
                .flatten()
                .all(|value| value.is_finite()),
            "surface geometry is finite"
        );
        assert!(
            triangles
                .iter()
                .flatten()
                .all(|index| (*index as usize) < positions.len()),
            "every surface triangle addresses a patch vertex"
        );
        Self {
            positions,
            normals,
            triangles,
            basins,
        }
    }

    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    pub fn normals(&self) -> &[[f32; 3]] {
        &self.normals
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn basins(&self) -> &[u32] {
        &self.basins
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let gradient = stretch.gradient();
        Self::new(
            self.positions
                .iter()
                .map(|position| stretch.dot(*position))
                .collect(),
            self.normals
                .iter()
                .map(|normal| {
                    (gradient * Vec3::from(*normal))
                        .normalize_or_zero()
                        .to_array()
                })
                .collect(),
            self.triangles.clone(),
            self.basins.clone(),
        )
    }

    pub fn bounds(&self) -> Bounds {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for position in &self.positions {
            for axis in 0..3 {
                min[axis] = min[axis].min(position[axis]);
                max[axis] = max[axis].max(position[axis]);
            }
        }
        Bounds::new(min, max)
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Self {
        let probe = grana_geometry::normal_probe(self.bounds().size());
        Self::new(
            self.positions
                .iter()
                .map(|position| reframe.point(*position))
                .collect(),
            self.positions
                .iter()
                .zip(&self.normals)
                .map(|(position, normal)| reframe.normal(*position, *normal, probe))
                .collect(),
            self.triangles.clone(),
            self.basins.clone(),
        )
    }

    fn merge(&self, other: &Self, base_basin: u32) -> Self {
        let mut positions = self.positions.clone();
        positions.extend_from_slice(&other.positions);
        let mut normals = self.normals.clone();
        normals.extend_from_slice(&other.normals);
        let base_vertex = self.positions.len() as u32;
        let mut triangles = self.triangles.clone();
        triangles.extend(
            other
                .triangles
                .iter()
                .map(|triangle| triangle.map(|vertex| vertex + base_vertex)),
        );
        let mut basins = self.basins.clone();
        basins.extend(other.basins.iter().map(|basin| basin + base_basin));
        Self {
            positions,
            normals,
            triangles,
            basins,
        }
    }
}

pub struct SurfaceTopology {
    info: TopologyInfo,
    basins: Vec<Basin>,
    accumulators: Vec<SampleAccumulator>,
    seams: Vec<Seam>,
    patches: SurfacePatches,
}

impl SurfaceTopology {
    pub fn new(
        info: TopologyInfo,
        basins: Vec<Basin>,
        accumulators: Vec<SampleAccumulator>,
        seams: Vec<Seam>,
        patches: SurfacePatches,
    ) -> Self {
        assert!(
            (basins.len() as u64) < u64::from(u32::MAX),
            "a surface frame holds fewer basins than the empty sentinel"
        );
        assert_eq!(
            accumulators.len(),
            basins.len() * info.channels(),
            "every watershed basin is measured in every channel"
        );
        assert!(
            seams
                .iter()
                .all(|seam| (seam.right() as usize) < basins.len()),
            "a seam joins two watershed basins"
        );
        assert!(
            patches
                .basins()
                .iter()
                .all(|basin| (*basin as usize) < basins.len()),
            "every surface triangle names a watershed basin"
        );
        Self {
            info,
            basins,
            accumulators,
            seams,
            patches,
        }
    }

    pub fn info(&self) -> TopologyInfo {
        self.info
    }

    pub fn level(&self) -> usize {
        self.info.resolution()
    }

    pub fn basins(&self) -> &[Basin] {
        &self.basins
    }

    pub fn accumulators(&self) -> &[SampleAccumulator] {
        &self.accumulators
    }

    pub fn seams(&self) -> &[Seam] {
        &self.seams
    }

    pub fn patches(&self) -> &SurfacePatches {
        &self.patches
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self::new(
            self.info.scaled(stretch),
            self.basins.clone(),
            self.accumulators.clone(),
            self.seams.clone(),
            self.patches.scaled(stretch),
        )
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Self {
        let anchor = self.patches.bounds().center();
        let moved = reframe.point(anchor);
        let shift = [0, 1, 2].map(|axis| moved[axis] - anchor[axis]);
        Self::new(
            self.info.rebased(shift),
            self.basins.clone(),
            self.accumulators.clone(),
            self.seams.clone(),
            self.patches.rebased(reframe),
        )
    }

    pub fn merge(&self, other: &Self) -> Option<Self> {
        if !self.info.shares_detection(other.info) {
            return None;
        }
        let base_basin = self.basins.len() as u32;
        let base_seed = self.info.seeds() as u32;
        let mut basins = self.basins.clone();
        basins.extend(other.basins.iter().map(|basin| {
            Basin::new(BasinParts {
                reach: basin.reach,
                voxels: basin.voxels,
                sum: basin.sum,
                low: basin.low,
                high: basin.high,
                contact: basin.contact.map(|contact| contact + base_basin),
                seed: basin.seed.map(|seed| seed + base_seed),
                truncated: basin.truncated,
            })
        }));
        let mut accumulators = self.accumulators.clone();
        accumulators.extend(other.accumulators.iter().copied());
        let mut seams = self.seams.clone();
        seams.extend(other.seams.iter().map(|seam| {
            Seam::new(
                seam.left() + base_basin,
                seam.right() + base_basin,
                seam.saddle(),
            )
        }));
        let info = self.info.with_sampling(
            self.info.span(),
            self.info.minimum(),
            self.info.seeds() + other.info.seeds(),
        );
        Some(Self::new(
            info,
            basins,
            accumulators,
            seams,
            self.patches.merge(&other.patches, base_basin),
        ))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.stored_bytes());
        let mut writer = Encoder::memory(&mut bytes);
        self.write(&mut writer);
        drop(writer);
        assert_eq!(
            bytes.len(),
            self.stored_bytes(),
            "the surface topology encodes its own size"
        );
        bytes
    }

    fn write(&self, writer: &mut Encoder<'_>) {
        let info = self.info;
        let placement = info.placement();
        let extent = placement.extent();
        writer.count(info.resolution());
        writer.count(info.channels());
        writer.count(info.detection());
        for value in [extent.x(), extent.y(), extent.z()] {
            writer.u32(value);
        }
        for axis in 0..3 {
            for value in placement.basis().column(axis) {
                writer.f32(value);
            }
        }
        for value in placement.origin() {
            writer.f32(value);
        }
        writer.f32(info.span());
        writer.count(info.seeds());
        writer.count(self.basins.len());
        for basin in &self.basins {
            writer.u32(basin.reach());
            writer.u64(basin.voxels());
            for value in basin.sum() {
                writer.f64(value);
            }
            for value in basin.low().into_iter().chain(basin.high()) {
                writer.u32(value);
            }
            writer.u32(basin.contact().unwrap_or(u32::MAX));
            writer.u32(basin.seed().unwrap_or(u32::MAX));
            writer.u8(u8::from(basin.truncated()));
        }
        writer.count(self.accumulators.len());
        for accumulator in &self.accumulators {
            let parts = accumulator.parts();
            writer.u64(parts.count);
            writer.f64(parts.mean);
            writer.f64(parts.squared);
            writer.f64(parts.minimum);
            writer.f64(parts.maximum);
            writer.f64(parts.sum);
        }
        writer.count(self.seams.len());
        for seam in &self.seams {
            writer.u32(seam.left());
            writer.u32(seam.right());
            writer.u32(seam.saddle());
        }
        let patches = &self.patches;
        writer.count(patches.positions().len());
        writer.count(patches.normals().len());
        writer.count(patches.triangles().len());
        writer.count(patches.basins().len());
        for position in patches.positions() {
            for value in position {
                writer.f32(*value);
            }
        }
        for normal in patches.normals() {
            for value in normal {
                writer.f32(*value);
            }
        }
        for triangle in patches.triangles() {
            for index in triangle {
                writer.u32(*index);
            }
        }
        for basin in patches.basins() {
            writer.u32(*basin);
        }
        writer.f32(info.minimum());
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        Self::decode(bytes).ok()
    }

    pub fn probe_reader<S: Read + Seek>(source: &mut S) -> Option<TopologyProbe> {
        let length = usize::try_from(source.seek(SeekFrom::End(0)).ok()?).ok()?;
        source.seek(SeekFrom::Start(0)).ok()?;
        let mut reader = Decoder::reader(source, length);
        Self::probe_decoder(&mut reader)
    }

    fn probe_decoder(reader: &mut Decoder<'_>) -> Option<TopologyProbe> {
        let level = reader.count(1).ok()?;
        let channels = reader.count(1).ok()?;
        let detection = reader.count(1).ok()?;
        if channels == 0 || detection >= channels {
            return None;
        }
        for _ in 0..3 {
            if reader.u32().ok()? == 0 {
                return None;
            }
        }
        let mut columns = [[0.0f32; 3]; 3];
        for column in &mut columns {
            for value in column {
                *value = reader.f32().ok()?;
                if !value.is_finite() {
                    return None;
                }
            }
        }
        for _ in 0..3 {
            if !reader.f32().ok()?.is_finite() {
                return None;
            }
        }
        let matrix = glam::Mat3::from_cols_array_2d(&columns);
        let volume = matrix.col(0).length() * matrix.col(1).length() * matrix.col(2).length();
        let determinant = matrix.determinant();
        if !(volume.is_finite() && determinant.is_finite() && determinant.abs() > 1.0e-6 * volume) {
            return None;
        }
        let span = reader.f32().ok()?;
        if !span.is_finite() || span < 0.0 {
            return None;
        }
        reader.count(1).ok()?;
        let basin_count = reader.count(BASIN_BYTES).ok()?;
        if basin_count as u64 >= u64::from(u32::MAX) {
            return None;
        }
        for _ in 0..basin_count {
            reader.u32().ok()?;
            reader.u64().ok()?;
            for _ in 0..3 {
                if !reader.f64().ok()?.is_finite() {
                    return None;
                }
            }
            for _ in 0..8 {
                reader.u32().ok()?;
            }
            reader.bool().ok()?;
        }
        let accumulator_count = reader.count(ACCUMULATOR_BYTES).ok()?;
        if accumulator_count != basin_count.checked_mul(channels)? {
            return None;
        }
        for _ in 0..accumulator_count {
            let count = reader.u64().ok()?;
            let mean = reader.f64().ok()?;
            let squared = reader.f64().ok()?;
            let minimum = reader.f64().ok()?;
            let maximum = reader.f64().ok()?;
            let sum = reader.f64().ok()?;
            let empty = count == 0
                && mean == 0.0
                && squared == 0.0
                && sum == 0.0
                && minimum == f64::INFINITY
                && maximum == f64::NEG_INFINITY;
            let ordered = count != 0
                && minimum <= mean
                && mean <= maximum
                && mean.is_finite()
                && squared.is_finite()
                && squared >= 0.0
                && sum.is_finite()
                && minimum.is_finite()
                && maximum.is_finite();
            if !empty && !ordered {
                return None;
            }
        }
        let seam_count = reader.count(SEAM_BYTES).ok()?;
        for _ in 0..seam_count {
            let left = reader.u32().ok()?;
            let right = reader.u32().ok()?;
            reader.u32().ok()?;
            if left >= right || right as usize >= basin_count {
                return None;
            }
        }
        let positions = reader.count(3 * size_of::<f32>()).ok()?;
        let normals = reader.count(3 * size_of::<f32>()).ok()?;
        let triangles = reader.count(3 * size_of::<u32>()).ok()?;
        let tagged = reader.count(size_of::<u32>()).ok()?;
        if positions != normals || triangles != tagged {
            return None;
        }
        for _ in 0..positions + normals {
            for _ in 0..3 {
                if !reader.f32().ok()?.is_finite() {
                    return None;
                }
            }
        }
        for _ in 0..triangles {
            for _ in 0..3 {
                if reader.u32().ok()? as usize >= positions {
                    return None;
                }
            }
        }
        for _ in 0..tagged {
            if reader.u32().ok()? as usize >= basin_count {
                return None;
            }
        }
        match reader.remaining() {
            0 => {}
            4 => {
                if !reader.f32().ok()?.is_finite() {
                    return None;
                }
            }
            _ => return None,
        }
        reader.done().ok()?;
        Some(TopologyProbe {
            level,
            basins: basin_count,
        })
    }

    fn decode(bytes: &[u8]) -> Result<Self, Fault> {
        let mut reader = Decoder::memory(bytes);
        Self::decode_stream(&mut reader)
    }

    fn decode_stream(reader: &mut Decoder<'_>) -> Result<Self, Fault> {
        let resolution = reader.count(1)?;
        let channels = reader.count(1)?;
        let detection = reader.count(1)?;
        if channels == 0 || detection >= channels {
            return Err(FAULT_VALUE);
        }
        let mut extent = [0u32; 3];
        for value in &mut extent {
            *value = reader.u32()?;
            if *value == 0 {
                return Err(FAULT_VALUE);
            }
        }
        let mut columns = [[0.0f32; 3]; 3];
        for column in &mut columns {
            for value in column {
                *value = finite(reader.f32()?)?;
            }
        }
        let mut origin = [0.0f32; 3];
        for value in &mut origin {
            *value = finite(reader.f32()?)?;
        }
        let placement = placement(extent, columns, origin)?;
        let span = reader.f32()?;
        if !span.is_finite() || span < 0.0 {
            return Err(FAULT_VALUE);
        }
        let seeds = reader.count(1)?;
        let basin_count = reader.count(BASIN_BYTES)?;
        if basin_count as u64 >= u64::from(u32::MAX) {
            return Err(FAULT_VALUE);
        }
        let mut basins = Vec::with_capacity(basin_count);
        for _ in 0..basin_count {
            let reach = reader.u32()?;
            let voxels = reader.u64()?;
            let mut sum = [0.0f64; 3];
            for value in &mut sum {
                *value = reader.f64()?;
                if !value.is_finite() {
                    return Err(FAULT_VALUE);
                }
            }
            let mut low = [0u32; 3];
            let mut high = [0u32; 3];
            for value in &mut low {
                *value = reader.u32()?;
            }
            for value in &mut high {
                *value = reader.u32()?;
            }
            let contact = reader.u32()?;
            let seed = reader.u32()?;
            let truncated = reader.bool()?;
            basins.push(Basin::new(BasinParts {
                reach,
                voxels,
                sum,
                low,
                high,
                contact: (contact != u32::MAX).then_some(contact),
                seed: (seed != u32::MAX).then_some(seed),
                truncated,
            }));
        }
        let accumulator_count = reader.count(ACCUMULATOR_BYTES)?;
        if accumulator_count != basin_count.checked_mul(channels).ok_or(FAULT_VALUE)? {
            return Err(FAULT_VALUE);
        }
        let mut accumulators = Vec::with_capacity(accumulator_count);
        for _ in 0..accumulator_count {
            let accumulator = SampleAccumulator::restore(AccumulatorParts {
                count: reader.u64()?,
                mean: reader.f64()?,
                squared: reader.f64()?,
                minimum: reader.f64()?,
                maximum: reader.f64()?,
                sum: reader.f64()?,
            })
            .ok_or(FAULT_VALUE)?;
            accumulators.push(accumulator);
        }
        let seam_count = reader.count(SEAM_BYTES)?;
        let mut seams = Vec::with_capacity(seam_count);
        for _ in 0..seam_count {
            let left = reader.u32()?;
            let right = reader.u32()?;
            let saddle = reader.u32()?;
            if left >= right || right as usize >= basin_count {
                return Err(FAULT_VALUE);
            }
            seams.push(Seam::new(left, right, saddle));
        }
        let positions = reader.count(3 * size_of::<f32>())?;
        let normals = reader.count(3 * size_of::<f32>())?;
        let triangles = reader.count(3 * size_of::<u32>())?;
        let tagged = reader.count(size_of::<u32>())?;
        if positions != normals || triangles != tagged {
            return Err(FAULT_VALUE);
        }
        let mut decoded_positions = Vec::with_capacity(positions);
        for _ in 0..positions {
            let mut values = [0.0f32; 3];
            for value in &mut values {
                *value = finite(reader.f32()?)?;
            }
            decoded_positions.push(values);
        }
        let mut decoded_normals = Vec::with_capacity(normals);
        for _ in 0..normals {
            let mut values = [0.0f32; 3];
            for value in &mut values {
                *value = finite(reader.f32()?)?;
            }
            decoded_normals.push(values);
        }
        let mut decoded_triangles = Vec::with_capacity(triangles);
        for _ in 0..triangles {
            let mut values = [0u32; 3];
            for value in &mut values {
                *value = reader.u32()?;
                if *value as usize >= positions {
                    return Err(FAULT_VALUE);
                }
            }
            decoded_triangles.push(values);
        }
        let mut tagged_basins = Vec::with_capacity(tagged);
        for _ in 0..tagged {
            let basin = reader.u32()?;
            if basin as usize >= basin_count {
                return Err(FAULT_VALUE);
            }
            tagged_basins.push(basin);
        }
        let (minimum, sampled) = match reader.remaining() {
            0 => (0.0, false),
            4 => (finite(reader.f32()?)?, true),
            _ => return Err(FAULT_VALUE),
        };
        reader.done()?;
        let patches = SurfacePatches::new(
            decoded_positions,
            decoded_normals,
            decoded_triangles,
            tagged_basins,
        );
        Ok(Self::new(
            TopologyInfo::new(resolution, channels, detection, placement).with_sampling(
                if sampled { span } else { 0.0 },
                minimum,
                seeds,
            ),
            basins,
            accumulators,
            seams,
            patches,
        ))
    }

    fn stored_bytes(&self) -> usize {
        let patches = &self.patches;
        INFO_BYTES
            + 3 * size_of::<u32>()
            + self.basins.len() * BASIN_BYTES
            + self.accumulators.len() * ACCUMULATOR_BYTES
            + self.seams.len() * SEAM_BYTES
            + 4 * size_of::<u32>()
            + size_of_val(patches.positions())
            + size_of_val(patches.normals())
            + size_of_val(patches.triangles())
            + size_of_val(patches.basins())
            + size_of::<f32>()
    }
}

const INFO_BYTES: usize = 7 * size_of::<u32>() + 13 * size_of::<f32>();
const BASIN_BYTES: usize = size_of::<u32>()
    + size_of::<u64>()
    + 3 * size_of::<f64>()
    + 6 * size_of::<u32>()
    + 2 * size_of::<u32>()
    + size_of::<u8>();
const ACCUMULATOR_BYTES: usize = size_of::<u64>() + 5 * size_of::<f64>();
const SEAM_BYTES: usize = 3 * size_of::<u32>();

fn finite(value: f32) -> Result<f32, Fault> {
    value.is_finite().then_some(value).ok_or(FAULT_VALUE)
}

fn placement(extent: [u32; 3], columns: [[f32; 3]; 3], origin: [f32; 3]) -> Result<Level, Fault> {
    let matrix = glam::Mat3::from_cols_array_2d(&columns);
    let volume = matrix.col(0).length() * matrix.col(1).length() * matrix.col(2).length();
    let determinant = matrix.determinant();
    if !(volume.is_finite() && determinant.is_finite() && determinant.abs() > 1.0e-6 * volume) {
        return Err(FAULT_VALUE);
    }
    Ok(Level::placed(
        Extent::new(extent[0], extent[1], extent[2]),
        Basis::new(columns),
        origin,
    ))
}

impl Payload for SurfaceTopology {
    fn encode(&self) -> Vec<u8> {
        self.to_bytes()
    }

    fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
        let mut writer = Encoder::writer(sink);
        self.write(&mut writer);
        match writer.fault() {
            None => Ok(()),
            Some(fault) => Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                fault.to_string(),
            )),
        }
    }

    fn stored_bytes(&self) -> u64 {
        SurfaceTopology::stored_bytes(self) as u64
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for SurfaceTopology {
    fn decode(bytes: &[u8]) -> Option<Self> {
        Self::from_bytes(bytes)
    }

    fn decode_reader<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let mut reader = Decoder::reader(source, length);
        Self::decode_stream(&mut reader).ok()
    }

    fn validate<S: Read + Seek>(source: &mut S) -> bool {
        Self::probe_reader(source).is_some()
    }
}

impl std::fmt::Debug for SurfaceTopology {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SurfaceTopology")
            .field("level", &self.info.resolution())
            .field("basins", &self.basins.len())
            .field("seams", &self.seams.len())
            .field("triangles", &self.patches.triangles().len())
            .field("bytes", &self.stored_bytes())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopologyProbe {
    level: usize,
    basins: usize,
}

impl TopologyProbe {
    pub fn level(self) -> usize {
        self.level
    }

    pub fn basins(self) -> usize {
        self.basins
    }
}

fn probe_of(payload: &SurfaceTopology) -> TopologyProbe {
    TopologyProbe {
        level: payload.level(),
        basins: payload.basins().len(),
    }
}

pub struct TopologyGeometry {
    stored: Stored<SurfaceTopology>,
    probe: TopologyProbe,
}

impl TopologyGeometry {
    pub fn resident(payload: SurfaceTopology) -> Self {
        let probe = probe_of(&payload);
        Self {
            stored: Stored::resident(payload),
            probe,
        }
    }

    pub fn paged(store: &Arc<SpillStore>, payload: SurfaceTopology) -> Result<Self, Error> {
        let probe = probe_of(&payload);
        Ok(Self {
            stored: Stored::paged(store, payload)?,
            probe,
        })
    }

    pub fn spilled(writer: SpilledWriter) -> Result<Self, Error> {
        let mut source = writer.reader();
        let probe = SurfaceTopology::probe_reader(&mut source).ok_or(Error::Corrupt)?;
        let store = writer.store();
        let id = writer.commit::<SurfaceTopology>()?;
        Ok(Self {
            stored: Stored::from_spill(&store, id),
            probe,
        })
    }

    pub fn from_spill(
        store: &Arc<SpillStore>,
        id: StoreId<SurfaceTopology>,
        probe: TopologyProbe,
    ) -> Self {
        Self {
            stored: Stored::from_spill(store, id),
            probe,
        }
    }

    pub fn probe(&self) -> TopologyProbe {
        self.probe
    }

    pub fn load(&self) -> Result<Arc<SurfaceTopology>, Error> {
        self.stored.load()
    }

    pub fn bytes(&self) -> Result<u64, Error> {
        self.stored.bytes()
    }

    pub fn write_blob(&self, writer: &mut Encoder<'_>) {
        grana_geometry::write_blob(&self.stored, writer);
    }

    pub fn replace(&self, payload: SurfaceTopology) -> Result<Self, Error> {
        let probe = probe_of(&payload);
        Ok(Self {
            stored: self.stored.replace(payload)?,
            probe,
        })
    }
}

impl Clone for TopologyGeometry {
    fn clone(&self) -> Self {
        Self {
            stored: self.stored.clone(),
            probe: self.probe,
        }
    }
}

impl std::fmt::Debug for TopologyGeometry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.stored.fmt(formatter)
    }
}
