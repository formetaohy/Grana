use std::any::Any;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use glam::Vec3;
use grana_codec::{Decoder, Encoder, FAULT_VALUE, Fault};
use grana_geometry::{Bounds, Decode, Payload, Reframe};
use grana_store::{Error, Page, RangeReader, SpillStore, SpilledWriter, StoreId, Stored};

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
        accumulators.extend(other.accumulators.iter().cloned());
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
        write_extended(writer);
        write_info(writer, info, self.basins.len());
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
        let mut blobs = Vec::with_capacity(self.accumulators.len());
        for accumulator in &self.accumulators {
            let parts = accumulator.parts();
            let blob = match (&parts.sketch, &parts.held) {
                (Some(bytes), None) => Some(bytes.clone()),
                (None, Some(values)) => Some(held_bytes(values)),
                (None, None) => None,
                (Some(_), Some(_)) => unreachable!("an accumulator holds a sketch or its samples"),
            };
            writer.u64(parts.count);
            writer.f64(parts.mean);
            writer.f64(parts.squared);
            writer.f64(parts.cubed.unwrap_or(0.0));
            writer.f64(parts.quartic.unwrap_or(0.0));
            writer.f64(parts.minimum);
            writer.f64(parts.maximum);
            writer.f64(parts.sum);
            let flags = u32::from(parts.cubed.is_some())
                | (u32::from(parts.sketch.is_some()) << 1)
                | (u32::from(parts.held.is_some()) << 2);
            writer.u32(flags);
            writer.u32(
                u32::try_from(blob.as_ref().map_or(0, Vec::len))
                    .expect("a sketch holds fewer than four billion bytes"),
            );
            blobs.push(blob);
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
        for blob in blobs.iter().flatten() {
            writer.blob(blob);
        }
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
        let first = reader.u32().ok()?;
        let second = reader.u32().ok()?;
        let extended = [first, second] == EXTENDED_MAGIC;
        let (level, channels) = if extended {
            (reader.count(1).ok()?, reader.count(1).ok()?)
        } else {
            (first as usize, second as usize)
        };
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
            for _ in 0..6 {
                reader.u32().ok()?;
            }
            let contact = reader.u32().ok()?;
            if contact != u32::MAX && contact as usize >= basin_count {
                return None;
            }
            reader.u32().ok()?;
            reader.bool().ok()?;
        }
        let accumulator_count = reader.count(accumulator_bytes(extended)).ok()?;
        if accumulator_count != basin_count.checked_mul(channels)? {
            return None;
        }
        let mut sketch_bytes = 0u64;
        let mut records = Vec::with_capacity(accumulator_count);
        for _ in 0..accumulator_count {
            let count = reader.u64().ok()?;
            let mean = reader.f64().ok()?;
            let squared = reader.f64().ok()?;
            let cubed = if extended { reader.f64().ok()? } else { 0.0 };
            let quartic = if extended { reader.f64().ok()? } else { 0.0 };
            let minimum = reader.f64().ok()?;
            let maximum = reader.f64().ok()?;
            let sum = reader.f64().ok()?;
            let (shaped, sketch_present, exact_present, sketch_len) = if extended {
                let flags = reader.u32().ok()?;
                let len = reader.u32().ok()? as usize;
                if flags & !0b111 != 0 {
                    return None;
                }
                sketch_bytes += if flags & 0b110 != 0 {
                    4 + len as u64
                } else {
                    0
                };
                (
                    flags & 0b01 != 0,
                    flags & 0b10 != 0,
                    flags & 0b100 != 0,
                    len,
                )
            } else {
                (false, false, false, 0)
            };
            records.push(AccumulatorRecord {
                count,
                mean,
                squared,
                cubed,
                quartic,
                minimum,
                maximum,
                sum,
                shaped,
                sketch_len,
                sketch_present,
                exact_present,
            });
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
        if extended {
            if !reader.f32().ok()?.is_finite() {
                return None;
            }
            for record in &records {
                let (sketch, held) = if record.sketch_present {
                    let bytes = reader.blob().ok()?;
                    if bytes.len() != record.sketch_len {
                        return None;
                    }
                    (Some(bytes), None)
                } else if record.exact_present {
                    let bytes = reader.blob().ok()?;
                    if bytes.len() != record.sketch_len {
                        return None;
                    }
                    (None, held_values(&bytes))
                } else {
                    (None, None)
                };
                let held = match (record.exact_present, held) {
                    (true, Some(values)) => Some(values),
                    (false, None) => None,
                    _ => return None,
                };
                if !parts_of(record, sketch, held).admissible() {
                    return None;
                }
            }
        } else {
            match reader.remaining() {
                0 => {}
                4 => {
                    if !reader.f32().ok()?.is_finite() {
                        return None;
                    }
                }
                _ => return None,
            }
            if records
                .iter()
                .any(|record| !parts_of(record, None, None).admissible())
            {
                return None;
            }
        }
        reader.done().ok()?;
        Some(TopologyProbe {
            level: u32::try_from(level).ok()?,
            channels: u32::try_from(channels).ok()?,
            basins: u32::try_from(basin_count).ok()?,
            seams: u32::try_from(seam_count).ok()?,
            positions: u32::try_from(positions).ok()?,
            triangles: u32::try_from(triangles).ok()?,
            extended,
            sketch_bytes,
        })
    }

    fn decode(bytes: &[u8]) -> Result<Self, Fault> {
        let mut reader = Decoder::memory(bytes);
        Self::decode_stream(&mut reader)
    }

    fn decode_stream(reader: &mut Decoder<'_>) -> Result<Self, Fault> {
        let first = reader.u32()?;
        let second = reader.u32()?;
        let extended = [first, second] == EXTENDED_MAGIC;
        let (resolution, channels) = if extended {
            (reader.count(1)?, reader.count(1)?)
        } else {
            (first as usize, second as usize)
        };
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
            if contact != u32::MAX && contact as usize >= basin_count {
                return Err(FAULT_VALUE);
            }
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
        let accumulator_count = reader.count(accumulator_bytes(extended))?;
        if accumulator_count != basin_count.checked_mul(channels).ok_or(FAULT_VALUE)? {
            return Err(FAULT_VALUE);
        }
        let mut records = Vec::with_capacity(accumulator_count);
        for _ in 0..accumulator_count {
            let count = reader.u64()?;
            let mean = reader.f64()?;
            let squared = reader.f64()?;
            let cubed = if extended { reader.f64()? } else { 0.0 };
            let quartic = if extended { reader.f64()? } else { 0.0 };
            let minimum = reader.f64()?;
            let maximum = reader.f64()?;
            let sum = reader.f64()?;
            let (shaped, sketch_present, exact_present, sketch_len) = if extended {
                let flags = reader.u32()?;
                if flags & !0b111 != 0 {
                    return Err(FAULT_VALUE);
                }
                (
                    flags & 0b01 != 0,
                    flags & 0b10 != 0,
                    flags & 0b100 != 0,
                    reader.u32()? as usize,
                )
            } else {
                (false, false, false, 0)
            };
            records.push(AccumulatorRecord {
                count,
                mean,
                squared,
                cubed,
                quartic,
                minimum,
                maximum,
                sum,
                shaped,
                sketch_len,
                sketch_present,
                exact_present,
            });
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
        let mut accumulators = Vec::with_capacity(records.len());
        let (minimum, sampled) = if extended {
            let minimum = finite(reader.f32()?)?;
            for record in &records {
                let (sketch, held) = if record.sketch_present {
                    let bytes = reader.blob()?;
                    if bytes.len() != record.sketch_len {
                        return Err(FAULT_VALUE);
                    }
                    (Some(bytes), None)
                } else if record.exact_present {
                    let bytes = reader.blob()?;
                    if bytes.len() != record.sketch_len {
                        return Err(FAULT_VALUE);
                    }
                    (None, held_values(&bytes))
                } else {
                    (None, None)
                };
                let held = match (record.exact_present, held) {
                    (true, Some(values)) => Some(values),
                    (false, None) => None,
                    _ => return Err(FAULT_VALUE),
                };
                accumulators.push(
                    SampleAccumulator::restore(parts_of(record, sketch, held))
                        .ok_or(FAULT_VALUE)?,
                );
            }
            (minimum, true)
        } else {
            let (minimum, sampled) = match reader.remaining() {
                0 => (0.0, false),
                4 => (finite(reader.f32()?)?, true),
                _ => return Err(FAULT_VALUE),
            };
            for record in &records {
                accumulators.push(
                    SampleAccumulator::restore(parts_of(record, None, None)).ok_or(FAULT_VALUE)?,
                );
            }
            (minimum, sampled)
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
        topology_layout(&probe_of(self)).length as usize
    }
}

const BASIN_BYTES: usize = size_of::<u32>()
    + size_of::<u64>()
    + 3 * size_of::<f64>()
    + 6 * size_of::<u32>()
    + 2 * size_of::<u32>()
    + size_of::<u8>();
const EXTENDED_MAGIC: [u32; 2] = [
    u32::from_le_bytes(*b"GTOP"),
    u32::from_le_bytes(*b"O2\x00\x00"),
];
const EXTENDED_HEADER: u64 = 2 * size_of::<u32>() as u64;

fn accumulator_bytes(extended: bool) -> usize {
    if extended {
        size_of::<u64>() + 7 * size_of::<f64>() + 2 * size_of::<u32>()
    } else {
        size_of::<u64>() + 5 * size_of::<f64>()
    }
}

fn parts_of(
    record: &AccumulatorRecord,
    sketch: Option<Vec<u8>>,
    held: Option<Vec<f64>>,
) -> AccumulatorParts {
    AccumulatorParts {
        count: record.count,
        mean: record.mean,
        squared: record.squared,
        cubed: record.shaped.then_some(record.cubed),
        quartic: record.shaped.then_some(record.quartic),
        minimum: record.minimum,
        maximum: record.maximum,
        sum: record.sum,
        sketch,
        held,
    }
}

fn held_values(bytes: &[u8]) -> Option<Vec<f64>> {
    let (chunks, remainder) = bytes.as_chunks::<8>();
    if !remainder.is_empty() {
        return None;
    }
    Some(
        chunks
            .iter()
            .map(|chunk| f64::from_le_bytes(*chunk))
            .collect(),
    )
}

fn held_bytes(values: &[f64]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

struct AccumulatorRecord {
    count: u64,
    mean: f64,
    squared: f64,
    cubed: f64,
    quartic: f64,
    minimum: f64,
    maximum: f64,
    sum: f64,
    shaped: bool,
    sketch_len: usize,
    sketch_present: bool,
    exact_present: bool,
}

fn write_extended(writer: &mut Encoder<'_>) {
    for word in EXTENDED_MAGIC {
        writer.u32(word);
    }
}
const SEAM_BYTES: usize = 3 * size_of::<u32>();
const HEADER_BYTES: u64 = 8 * size_of::<u32>() as u64 + 13 * size_of::<f32>() as u64;
const POSITION_BYTES: usize = 3 * size_of::<f32>();
const CONTACT_AT: usize =
    size_of::<u32>() + size_of::<u64>() + 3 * size_of::<f64>() + 6 * size_of::<u32>();
const SEED_AT: usize = CONTACT_AT + size_of::<u32>();
const STREAM_CHUNK: usize = 8192;

struct TopologyLayout {
    basins_at: u64,
    accumulators_at: u64,
    seams_at: u64,
    positions_at: u64,
    normals_at: u64,
    triangles_at: u64,
    tagged_at: u64,
    sketches_at: u64,
    length: u64,
}

fn topology_layout(probe: &TopologyProbe) -> TopologyLayout {
    let basins_at = HEADER_BYTES + if probe.extended { EXTENDED_HEADER } else { 0 };
    let accumulators_at =
        basins_at + probe.basins as u64 * BASIN_BYTES as u64 + size_of::<u32>() as u64;
    let seams_at = accumulators_at
        + probe.basins as u64 * probe.channels as u64 * accumulator_bytes(probe.extended) as u64
        + size_of::<u32>() as u64;
    let positions_at =
        seams_at + probe.seams as u64 * SEAM_BYTES as u64 + 4 * size_of::<u32>() as u64;
    let normals_at = positions_at + probe.positions as u64 * POSITION_BYTES as u64;
    let triangles_at = normals_at + probe.positions as u64 * POSITION_BYTES as u64;
    let tagged_at = triangles_at + probe.triangles as u64 * 3 * size_of::<u32>() as u64;
    let sketches_at =
        tagged_at + probe.triangles as u64 * size_of::<u32>() as u64 + size_of::<f32>() as u64;
    let length = sketches_at + probe.sketch_bytes;
    TopologyLayout {
        basins_at,
        accumulators_at,
        seams_at,
        positions_at,
        normals_at,
        triangles_at,
        tagged_at,
        sketches_at,
        length,
    }
}

fn read_info<S: Read + Seek>(source: &mut S, probe: &TopologyProbe) -> Option<TopologyInfo> {
    let length = source.seek(SeekFrom::End(0)).ok()?;
    let layout = topology_layout(probe);
    let sampled = length == layout.length;
    if !sampled && length + size_of::<f32>() as u64 != layout.length {
        return None;
    }
    source
        .seek(SeekFrom::Start(if probe.extended {
            EXTENDED_HEADER
        } else {
            0
        }))
        .ok()?;
    let mut reader = Decoder::reader(source, HEADER_BYTES as usize);
    let resolution = reader.u32().ok()? as usize;
    let channels = reader.u32().ok()? as usize;
    let detection = reader.u32().ok()? as usize;
    if channels == 0 || detection >= channels {
        return None;
    }
    let mut extent = [0u32; 3];
    for value in &mut extent {
        *value = reader.u32().ok()?;
        if *value == 0 {
            return None;
        }
    }
    let mut columns = [[0.0f32; 3]; 3];
    for column in &mut columns {
        for value in column {
            *value = finite(reader.f32().ok()?).ok()?;
        }
    }
    let mut origin = [0.0f32; 3];
    for value in &mut origin {
        *value = finite(reader.f32().ok()?).ok()?;
    }
    let placed = placement(extent, columns, origin).ok()?;
    let span = reader.f32().ok()?;
    if !span.is_finite() || span < 0.0 {
        return None;
    }
    let seeds = reader.u32().ok()? as usize;
    reader.u32().ok()?;
    if reader.remaining() != 0 {
        return None;
    }
    let minimum = if sampled {
        source
            .seek(SeekFrom::Start(
                layout.sketches_at - size_of::<f32>() as u64,
            ))
            .ok()?;
        let mut bytes = [0u8; size_of::<f32>()];
        source.read_exact(&mut bytes).ok()?;
        let value = f32::from_le_bytes(bytes);
        if !value.is_finite() {
            return None;
        }
        value
    } else {
        0.0
    };
    Some(
        TopologyInfo::new(resolution, channels, detection, placed).with_sampling(
            if sampled { span } else { 0.0 },
            minimum,
            seeds,
        ),
    )
}

fn copy_span<S: Read + Seek>(
    source: &mut S,
    at: u64,
    length: u64,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; 256 * 1024];
    let mut left = length;
    while left > 0 {
        let take = left.min(buffer.len() as u64) as usize;
        if source.read_exact(&mut buffer[..take]).is_err() {
            return false;
        }
        encoder.raw(&buffer[..take]);
        left -= take as u64;
    }
    true
}

fn point_at(bytes: &[u8]) -> [f32; 3] {
    [0, 1, 2].map(|axis| {
        f32::from_le_bytes([
            bytes[axis * 4],
            bytes[axis * 4 + 1],
            bytes[axis * 4 + 2],
            bytes[axis * 4 + 3],
        ])
    })
}

fn write_point(encoder: &mut Encoder<'_>, point: [f32; 3]) {
    for value in point {
        encoder.f32(value);
    }
}

fn position_bounds<S: Read + Seek>(source: &mut S, at: u64, count: usize) -> Option<Bounds> {
    source.seek(SeekFrom::Start(at)).ok()?;
    let mut buffer = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut left = count;
    while left > 0 {
        let take = left.min(STREAM_CHUNK);
        source
            .read_exact(&mut buffer[..take * POSITION_BYTES])
            .ok()?;
        for chunk in buffer[..take * POSITION_BYTES]
            .as_chunks::<POSITION_BYTES>()
            .0
        {
            let point = point_at(chunk);
            for axis in 0..3 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        left -= take;
    }
    Some(Bounds::new(min, max))
}

fn scaled_positions<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    stretch: Stretch,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut left = count;
    while left > 0 {
        let take = left.min(STREAM_CHUNK);
        if source
            .read_exact(&mut buffer[..take * POSITION_BYTES])
            .is_err()
        {
            return false;
        }
        for chunk in buffer[..take * POSITION_BYTES]
            .as_chunks::<POSITION_BYTES>()
            .0
        {
            write_point(encoder, stretch.dot(point_at(chunk)));
        }
        left -= take;
    }
    true
}

fn scaled_normals<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    stretch: Stretch,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let gradient = stretch.gradient();
    let mut buffer = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut left = count;
    while left > 0 {
        let take = left.min(STREAM_CHUNK);
        if source
            .read_exact(&mut buffer[..take * POSITION_BYTES])
            .is_err()
        {
            return false;
        }
        for chunk in buffer[..take * POSITION_BYTES]
            .as_chunks::<POSITION_BYTES>()
            .0
        {
            let normal = (gradient * Vec3::from(point_at(chunk))).normalize_or_zero();
            write_point(encoder, normal.to_array());
        }
        left -= take;
    }
    true
}

fn rebased_positions<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    reframe: &Reframe<'_>,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut left = count;
    while left > 0 {
        let take = left.min(STREAM_CHUNK);
        if source
            .read_exact(&mut buffer[..take * POSITION_BYTES])
            .is_err()
        {
            return false;
        }
        for chunk in buffer[..take * POSITION_BYTES]
            .as_chunks::<POSITION_BYTES>()
            .0
        {
            let moved = reframe.point(point_at(chunk));
            assert!(
                moved.iter().all(|value| value.is_finite()),
                "a rebased surface stays at finite positions"
            );
            write_point(encoder, moved);
        }
        left -= take;
    }
    true
}

fn rebased_normals<S: Read + Seek>(
    source: &mut S,
    positions_at: u64,
    normals_at: u64,
    count: usize,
    reframe: &Reframe<'_>,
    probe: f32,
    encoder: &mut Encoder<'_>,
) -> bool {
    let mut positions = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut normals = [0u8; STREAM_CHUNK * POSITION_BYTES];
    let mut done = 0usize;
    while done < count {
        let take = (count - done).min(STREAM_CHUNK);
        let bytes = take * POSITION_BYTES;
        if source
            .seek(SeekFrom::Start(
                positions_at + (done * POSITION_BYTES) as u64,
            ))
            .is_err()
            || source.read_exact(&mut positions[..bytes]).is_err()
            || source
                .seek(SeekFrom::Start(normals_at + (done * POSITION_BYTES) as u64))
                .is_err()
            || source.read_exact(&mut normals[..bytes]).is_err()
        {
            return false;
        }
        for (position, normal) in positions[..bytes]
            .as_chunks::<POSITION_BYTES>()
            .0
            .iter()
            .zip(normals[..bytes].as_chunks::<POSITION_BYTES>().0.iter())
        {
            write_point(
                encoder,
                reframe.normal(point_at(position), point_at(normal), probe),
            );
        }
        done += take;
    }
    true
}

fn patch_values<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    base: u32,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; 16384 * size_of::<u32>()];
    let mut left = count;
    while left > 0 {
        let take = left.min(16384);
        let bytes = take * size_of::<u32>();
        if source.read_exact(&mut buffer[..bytes]).is_err() {
            return false;
        }
        for chunk in buffer[..bytes].as_chunks_mut::<{ size_of::<u32>() }>().0 {
            let value = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            match value.checked_add(base) {
                Some(patched) => chunk.copy_from_slice(&patched.to_le_bytes()),
                None => return false,
            }
        }
        encoder.raw(&buffer[..bytes]);
        left -= take;
    }
    true
}

fn patch_basins<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    base_basin: u32,
    base_seed: u32,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; 512 * BASIN_BYTES];
    let mut left = count;
    while left > 0 {
        let take = left.min(512);
        let bytes = take * BASIN_BYTES;
        if source.read_exact(&mut buffer[..bytes]).is_err() {
            return false;
        }
        for record in buffer[..bytes].as_chunks_mut::<BASIN_BYTES>().0 {
            for (offset, base) in [(CONTACT_AT, base_basin), (SEED_AT, base_seed)] {
                let value = u32::from_le_bytes([
                    record[offset],
                    record[offset + 1],
                    record[offset + 2],
                    record[offset + 3],
                ]);
                if value != u32::MAX {
                    match value.checked_add(base) {
                        Some(patched) => {
                            record[offset..offset + 4].copy_from_slice(&patched.to_le_bytes())
                        }
                        None => return false,
                    }
                }
            }
        }
        encoder.raw(&buffer[..bytes]);
        left -= take;
    }
    true
}

fn patch_seams<S: Read + Seek>(
    source: &mut S,
    at: u64,
    count: usize,
    base: u32,
    encoder: &mut Encoder<'_>,
) -> bool {
    if source.seek(SeekFrom::Start(at)).is_err() {
        return false;
    }
    let mut buffer = [0u8; 4096 * SEAM_BYTES];
    let mut left = count;
    while left > 0 {
        let take = left.min(4096);
        let bytes = take * SEAM_BYTES;
        if source.read_exact(&mut buffer[..bytes]).is_err() {
            return false;
        }
        for record in buffer[..bytes].as_chunks_mut::<SEAM_BYTES>().0 {
            for offset in [0, size_of::<u32>()] {
                let value = u32::from_le_bytes([
                    record[offset],
                    record[offset + 1],
                    record[offset + 2],
                    record[offset + 3],
                ]);
                match value.checked_add(base) {
                    Some(patched) => {
                        record[offset..offset + 4].copy_from_slice(&patched.to_le_bytes())
                    }
                    None => return false,
                }
            }
        }
        encoder.raw(&buffer[..bytes]);
        left -= take;
    }
    true
}

fn streamed_topology(
    writer: SpilledWriter,
    probe: TopologyProbe,
) -> Result<TopologyGeometry, Error> {
    let store = writer.store();
    let id = writer.finish::<SurfaceTopology>()?;
    Ok(TopologyGeometry {
        stored: Stored::from_spill(&store, id),
        probe,
    })
}

fn write_info(writer: &mut Encoder<'_>, info: TopologyInfo, basins: usize) {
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
    writer.count(basins);
}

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
    level: u32,
    channels: u32,
    basins: u32,
    seams: u32,
    positions: u32,
    triangles: u32,
    extended: bool,
    sketch_bytes: u64,
}

impl TopologyProbe {
    pub fn level(self) -> usize {
        self.level as usize
    }

    pub fn basins(self) -> usize {
        self.basins as usize
    }
}

fn probe_of(payload: &SurfaceTopology) -> TopologyProbe {
    TopologyProbe {
        level: u32::try_from(payload.level())
            .expect("a surface topology level holds fewer than four billion entries"),
        channels: u32::try_from(payload.info().channels())
            .expect("a surface topology channel count holds fewer than four billion entries"),
        basins: u32::try_from(payload.basins().len())
            .expect("a surface topology basin count holds fewer than four billion entries"),
        seams: u32::try_from(payload.seams().len())
            .expect("a surface topology seam count holds fewer than four billion entries"),
        positions: u32::try_from(payload.patches().positions().len())
            .expect("a surface topology position count holds fewer than four billion entries"),
        triangles: u32::try_from(payload.patches().triangles().len())
            .expect("a surface topology triangle count holds fewer than four billion entries"),
        extended: true,
        sketch_bytes: payload
            .accumulators()
            .iter()
            .map(|accumulator| {
                let parts = accumulator.parts();
                let sketch = parts
                    .sketch
                    .as_ref()
                    .map_or(0, |bytes| 4 + bytes.len() as u64);
                let held = parts
                    .held
                    .as_ref()
                    .map_or(0, |values| 4 + (values.len() * size_of::<f64>()) as u64);
                sketch + held
            })
            .sum(),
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

    pub fn scaled(&self, stretch: Stretch) -> Result<Self, Error> {
        match &self.stored {
            Stored::Resident(payload) => self.replace(payload.scaled(stretch)),
            Stored::Paged(page) => self.scaled_spilled(page, stretch),
        }
    }

    fn scaled_spilled(
        &self,
        page: &Arc<Page<SurfaceTopology>>,
        stretch: Stretch,
    ) -> Result<Self, Error> {
        let probe = self.probe;
        let layout = topology_layout(&probe);
        let Some((_, mut source)) = page.seekable_source()? else {
            return Err(Error::Corrupt);
        };
        let info = read_info(&mut source, &probe)
            .ok_or(Error::Corrupt)?
            .scaled(stretch);
        let accumulators = probe.basins as usize * probe.channels as usize;
        let mut writer = page.store().spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            if probe.extended {
                write_extended(&mut encoder);
            }
            write_info(&mut encoder, info, probe.basins as usize);
            copied &= copy_span(
                &mut source,
                layout.basins_at,
                probe.basins as u64 * BASIN_BYTES as u64,
                &mut encoder,
            );
            encoder.count(accumulators);
            copied &= copy_span(
                &mut source,
                layout.accumulators_at,
                accumulators as u64 * accumulator_bytes(probe.extended) as u64,
                &mut encoder,
            );
            encoder.count(probe.seams as usize);
            copied &= copy_span(
                &mut source,
                layout.seams_at,
                probe.seams as u64 * SEAM_BYTES as u64,
                &mut encoder,
            );
            encoder.count(probe.positions as usize);
            encoder.count(probe.positions as usize);
            encoder.count(probe.triangles as usize);
            encoder.count(probe.triangles as usize);
            copied &= scaled_positions(
                &mut source,
                layout.positions_at,
                probe.positions as usize,
                stretch,
                &mut encoder,
            );
            copied &= scaled_normals(
                &mut source,
                layout.normals_at,
                probe.positions as usize,
                stretch,
                &mut encoder,
            );
            copied &= copy_span(
                &mut source,
                layout.triangles_at,
                probe.triangles as u64 * 3 * size_of::<u32>() as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut source,
                layout.tagged_at,
                probe.triangles as u64 * size_of::<u32>() as u64,
                &mut encoder,
            );
            encoder.f32(info.minimum());
            if probe.extended {
                copied &= copy_span(
                    &mut source,
                    layout.sketches_at,
                    probe.sketch_bytes,
                    &mut encoder,
                );
            }
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_topology(writer, probe)
    }

    pub fn rebased(&self, reframe: &Reframe<'_>) -> Result<Self, Error> {
        match &self.stored {
            Stored::Resident(payload) => self.replace(payload.rebased(reframe)),
            Stored::Paged(page) => self.rebased_spilled(page, reframe),
        }
    }

    fn rebased_spilled(
        &self,
        page: &Arc<Page<SurfaceTopology>>,
        reframe: &Reframe<'_>,
    ) -> Result<Self, Error> {
        let probe = self.probe;
        let layout = topology_layout(&probe);
        let Some((_, mut source)) = page.seekable_source()? else {
            return Err(Error::Corrupt);
        };
        let bounds = position_bounds(&mut source, layout.positions_at, probe.positions as usize)
            .ok_or(Error::Corrupt)?;
        let anchor = bounds.center();
        let moved = reframe.point(anchor);
        let shift = [0, 1, 2].map(|axis| moved[axis] - anchor[axis]);
        let info = read_info(&mut source, &probe)
            .ok_or(Error::Corrupt)?
            .rebased(shift);
        let normal = grana_geometry::normal_probe(bounds.size());
        let accumulators = probe.basins as usize * probe.channels as usize;
        let mut writer = page.store().spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            if probe.extended {
                write_extended(&mut encoder);
            }
            write_info(&mut encoder, info, probe.basins as usize);
            copied &= copy_span(
                &mut source,
                layout.basins_at,
                probe.basins as u64 * BASIN_BYTES as u64,
                &mut encoder,
            );
            encoder.count(accumulators);
            copied &= copy_span(
                &mut source,
                layout.accumulators_at,
                accumulators as u64 * accumulator_bytes(probe.extended) as u64,
                &mut encoder,
            );
            encoder.count(probe.seams as usize);
            copied &= copy_span(
                &mut source,
                layout.seams_at,
                probe.seams as u64 * SEAM_BYTES as u64,
                &mut encoder,
            );
            encoder.count(probe.positions as usize);
            encoder.count(probe.positions as usize);
            encoder.count(probe.triangles as usize);
            encoder.count(probe.triangles as usize);
            copied &= rebased_positions(
                &mut source,
                layout.positions_at,
                probe.positions as usize,
                reframe,
                &mut encoder,
            );
            copied &= rebased_normals(
                &mut source,
                layout.positions_at,
                layout.normals_at,
                probe.positions as usize,
                reframe,
                normal,
                &mut encoder,
            );
            copied &= copy_span(
                &mut source,
                layout.triangles_at,
                probe.triangles as u64 * 3 * size_of::<u32>() as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut source,
                layout.tagged_at,
                probe.triangles as u64 * size_of::<u32>() as u64,
                &mut encoder,
            );
            encoder.f32(info.minimum());
            if probe.extended {
                copied &= copy_span(
                    &mut source,
                    layout.sketches_at,
                    probe.sketch_bytes,
                    &mut encoder,
                );
            }
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        streamed_topology(writer, probe)
    }

    pub fn merge(&self, other: &Self) -> Result<Option<Self>, Error> {
        match (&self.stored, &other.stored) {
            (Stored::Resident(left), Stored::Resident(right)) => Ok(match left.merge(right) {
                Some(merged) => Some(self.replace(merged)?),
                None => None,
            }),
            _ => self.merge_spilled(other),
        }
    }

    fn opened(
        &self,
        store: &Arc<SpillStore>,
    ) -> Result<(Arc<Page<SurfaceTopology>>, RangeReader), Error> {
        match &self.stored {
            Stored::Paged(page) => Ok((
                Arc::clone(page),
                page.seekable_source()?
                    .map(|(_, source)| source)
                    .ok_or(Error::Corrupt)?,
            )),
            Stored::Resident(payload) => {
                let mut writer = store.spill_writer(payload.stored_bytes() as u64)?;
                payload.encode_to(&mut writer).map_err(|_| Error::Corrupt)?;
                let page_store = writer.store();
                let id = writer.finish::<SurfaceTopology>()?;
                let page = Page::from_spill(&page_store, id);
                let source = page
                    .seekable_source()?
                    .map(|(_, source)| source)
                    .ok_or(Error::Corrupt)?;
                Ok((page, source))
            }
        }
    }

    fn merge_spilled(&self, other: &Self) -> Result<Option<Self>, Error> {
        if self.probe.extended != other.probe.extended {
            let left = self.load()?;
            let right = other.load()?;
            return Ok(match left.merge(&right) {
                Some(merged) => Some(self.replace(merged)?),
                None => None,
            });
        }
        let store = match &self.stored {
            Stored::Paged(page) => page.store(),
            Stored::Resident(_) => match &other.stored {
                Stored::Paged(page) => page.store(),
                Stored::Resident(_) => return Err(Error::Corrupt),
            },
        };
        let (_left_page, mut left_source) = self.opened(&store)?;
        let (_right_page, mut right_source) = other.opened(&store)?;
        let left_info = read_info(&mut left_source, &self.probe).ok_or(Error::Corrupt)?;
        let right_info = read_info(&mut right_source, &other.probe).ok_or(Error::Corrupt)?;
        if !left_info.shares_detection(right_info) {
            return Ok(None);
        }
        let base_basin = self.probe.basins;
        let base_seed = u32::try_from(left_info.seeds()).map_err(|_| Error::Corrupt)?;
        let base_vertex = self.probe.positions;
        let basins = self
            .probe
            .basins
            .checked_add(other.probe.basins)
            .ok_or(Error::Corrupt)?;
        let seams = self
            .probe
            .seams
            .checked_add(other.probe.seams)
            .ok_or(Error::Corrupt)?;
        let positions = self
            .probe
            .positions
            .checked_add(other.probe.positions)
            .ok_or(Error::Corrupt)?;
        let triangles = self
            .probe
            .triangles
            .checked_add(other.probe.triangles)
            .ok_or(Error::Corrupt)?;
        let seeds = left_info
            .seeds()
            .checked_add(right_info.seeds())
            .ok_or(Error::Corrupt)?;
        let info = left_info.with_sampling(left_info.span(), left_info.minimum(), seeds);
        let sketch_bytes = self
            .probe
            .sketch_bytes
            .checked_add(other.probe.sketch_bytes)
            .ok_or(Error::Corrupt)?;
        let probe = TopologyProbe {
            level: self.probe.level,
            channels: self.probe.channels,
            basins,
            seams,
            positions,
            triangles,
            extended: self.probe.extended,
            sketch_bytes,
        };
        let layout = topology_layout(&probe);
        let left = topology_layout(&self.probe);
        let right = topology_layout(&other.probe);
        let channels = left_info.channels();
        let mut writer = store.spill_writer(layout.length)?;
        let mut copied = true;
        {
            let mut encoder = Encoder::writer(&mut writer);
            if probe.extended {
                write_extended(&mut encoder);
            }
            write_info(&mut encoder, info, basins as usize);
            copied &= copy_span(
                &mut left_source,
                left.basins_at,
                self.probe.basins as u64 * BASIN_BYTES as u64,
                &mut encoder,
            );
            copied &= patch_basins(
                &mut right_source,
                right.basins_at,
                other.probe.basins as usize,
                base_basin,
                base_seed,
                &mut encoder,
            );
            encoder.count(basins as usize * channels);
            copied &= copy_span(
                &mut left_source,
                left.accumulators_at,
                self.probe.basins as u64
                    * channels as u64
                    * accumulator_bytes(self.probe.extended) as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut right_source,
                right.accumulators_at,
                other.probe.basins as u64
                    * channels as u64
                    * accumulator_bytes(other.probe.extended) as u64,
                &mut encoder,
            );
            encoder.count(seams as usize);
            copied &= copy_span(
                &mut left_source,
                left.seams_at,
                self.probe.seams as u64 * SEAM_BYTES as u64,
                &mut encoder,
            );
            copied &= patch_seams(
                &mut right_source,
                right.seams_at,
                other.probe.seams as usize,
                base_basin,
                &mut encoder,
            );
            encoder.count(positions as usize);
            encoder.count(positions as usize);
            encoder.count(triangles as usize);
            encoder.count(triangles as usize);
            copied &= copy_span(
                &mut left_source,
                left.positions_at,
                self.probe.positions as u64 * POSITION_BYTES as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut right_source,
                right.positions_at,
                other.probe.positions as u64 * POSITION_BYTES as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut left_source,
                left.normals_at,
                self.probe.positions as u64 * POSITION_BYTES as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut right_source,
                right.normals_at,
                other.probe.positions as u64 * POSITION_BYTES as u64,
                &mut encoder,
            );
            copied &= copy_span(
                &mut left_source,
                left.triangles_at,
                self.probe.triangles as u64 * 3 * size_of::<u32>() as u64,
                &mut encoder,
            );
            copied &= patch_values(
                &mut right_source,
                right.triangles_at,
                other.probe.triangles as usize * 3,
                base_vertex,
                &mut encoder,
            );
            copied &= copy_span(
                &mut left_source,
                left.tagged_at,
                self.probe.triangles as u64 * size_of::<u32>() as u64,
                &mut encoder,
            );
            copied &= patch_values(
                &mut right_source,
                right.tagged_at,
                other.probe.triangles as usize,
                base_basin,
                &mut encoder,
            );
            encoder.f32(info.minimum());
            if probe.extended {
                copied &= copy_span(
                    &mut left_source,
                    left.sketches_at,
                    self.probe.sketch_bytes,
                    &mut encoder,
                );
                copied &= copy_span(
                    &mut right_source,
                    right.sketches_at,
                    other.probe.sketch_bytes,
                    &mut encoder,
                );
            }
            copied &= encoder.fault().is_none();
        }
        if !copied {
            return Err(Error::Corrupt);
        }
        Ok(Some(streamed_topology(writer, probe)?))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleAccumulator;

    fn basin() -> Basin {
        Basin::new(BasinParts {
            reach: 1,
            voxels: 64,
            sum: [1.0, 2.0, 3.0],
            low: [0, 0, 0],
            high: [3, 3, 3],
            contact: None,
            seed: Some(0),
            truncated: false,
        })
    }

    fn filled(values: std::ops::Range<u32>) -> SampleAccumulator {
        let mut accumulator = SampleAccumulator::new();
        for value in values {
            accumulator.push(f64::from(value * value % 97));
        }
        accumulator
    }

    fn fixture(accumulators: Vec<SampleAccumulator>) -> SurfaceTopology {
        let info = TopologyInfo::new(
            0,
            1,
            0,
            Level::placed(
                Extent::new(4, 4, 4),
                Basis::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
                [0.0, 0.0, 0.0],
            ),
        );
        SurfaceTopology::new(
            info,
            vec![basin(), basin()],
            accumulators,
            vec![Seam::new(0, 1, 10)],
            SurfacePatches::new(Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        )
    }

    #[test]
    fn an_extended_topology_round_trips_its_accumulator_sketches() {
        let held = filled(0..60);
        let expected = held.statistics().expect("the sample is counted");
        assert!(expected.median().is_some());
        assert!(expected.skewness().is_some());
        let topology = fixture(vec![held, filled(5..80)]);
        let bytes = topology.to_bytes();
        let probe = SurfaceTopology::probe_reader(&mut std::io::Cursor::new(&bytes))
            .expect("the extended payload probes");
        assert_eq!(probe.basins(), 2);
        let restored = SurfaceTopology::from_bytes(&bytes).expect("the extended payload decodes");
        let measured = restored.accumulators()[0]
            .statistics()
            .expect("the sample is counted");
        assert_eq!(measured.mean(), expected.mean());
        assert_eq!(measured.median(), expected.median());
        assert_eq!(measured.skewness(), expected.skewness());
        assert_eq!(measured.kurtosis(), expected.kurtosis());
    }

    #[test]
    fn a_legacy_topology_decodes_without_shape_statistics() {
        let held = filled(0..60);
        let parts = held.parts();
        let info = TopologyInfo::new(
            0,
            1,
            0,
            Level::placed(
                Extent::new(4, 4, 4),
                Basis::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]),
                [0.0, 0.0, 0.0],
            ),
        );
        let mut bytes = Vec::new();
        {
            let mut writer = Encoder::memory(&mut bytes);
            write_info(&mut writer, info, 2);
            for _ in 0..2 {
                writer.u32(1);
                writer.u64(64);
                for value in [1.0, 2.0, 3.0] {
                    writer.f64(value);
                }
                for _ in 0..6 {
                    writer.u32(0);
                }
                writer.u32(u32::MAX);
                writer.u32(0);
                writer.u8(0);
            }
            writer.count(2);
            for _ in 0..2 {
                writer.u64(parts.count);
                writer.f64(parts.mean);
                writer.f64(parts.squared);
                writer.f64(parts.minimum);
                writer.f64(parts.maximum);
                writer.f64(parts.sum);
            }
            writer.count(1);
            writer.u32(0);
            writer.u32(1);
            writer.u32(10);
            writer.count(0);
            writer.count(0);
            writer.count(0);
            writer.count(0);
            writer.f32(0.0);
        }
        let probe = SurfaceTopology::probe_reader(&mut std::io::Cursor::new(&bytes))
            .expect("the legacy payload probes");
        assert_eq!(probe.basins(), 2);
        let restored = SurfaceTopology::from_bytes(&bytes).expect("the legacy payload decodes");
        let measured = restored.accumulators()[0]
            .statistics()
            .expect("the sample is counted");
        assert_eq!(measured.mean(), parts.mean);
        assert_eq!(measured.median(), None);
        assert_eq!(measured.skewness(), None);
    }
}
