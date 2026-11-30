use std::any::Any;
use std::sync::Arc;

use grana_store::{Decode, Payload};

use crate::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot, SpotSet};

const SPOT_BYTES: usize = std::mem::size_of::<Spot>();
const RECORD_BYTES: usize = 32;
const ID_BYTES: usize = 4;
const STATISTICS_BYTES: usize = 24;
const HEADER_BYTES: usize = 12;

pub struct SpotPage {
    spots: Arc<SpotSet>,
}

impl SpotPage {
    pub fn new(spots: Arc<SpotSet>) -> Self {
        Self { spots }
    }

    pub fn spots(&self) -> Arc<SpotSet> {
        Arc::clone(&self.spots)
    }
}

impl Payload for SpotPage {
    fn encode(&self) -> Vec<u8> {
        let set = self.spots.as_ref();
        let spots = set.spots();
        let intensities = set.intensities();
        let table = intensities.values();
        let mut bytes = Vec::with_capacity(encoded_bytes(spots.len(), intensities.channels()));
        bytes.extend_from_slice(&(set.level() as u32).to_le_bytes());
        bytes.extend_from_slice(&(spots.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(intensities.channels() as u32).to_le_bytes());
        for id in set.ids().as_slice() {
            bytes.extend_from_slice(&id.raw().to_le_bytes());
        }
        for spot in spots {
            for value in spot.center().into_iter().chain(spot.sigma()) {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&spot.quality().to_le_bytes());
            bytes.extend_from_slice(&spot.group().unwrap_or(u32::MAX).to_le_bytes());
        }
        for statistics in table {
            match statistics {
                Some(statistics) => {
                    bytes.extend_from_slice(&statistics.mean().to_le_bytes());
                    bytes.extend_from_slice(&statistics.minimum().to_le_bytes());
                    bytes.extend_from_slice(&statistics.maximum().to_le_bytes());
                    bytes.extend_from_slice(&statistics.deviation().to_le_bytes());
                    bytes.extend_from_slice(&statistics.sum().to_le_bytes());
                }
                None => {
                    bytes.extend_from_slice(&f32::NAN.to_le_bytes());
                    bytes.extend_from_slice(&[0u8; STATISTICS_BYTES - 4]);
                }
            }
        }
        bytes
    }

    fn stored_bytes(&self) -> u64 {
        let set = self.spots.as_ref();
        (set.len() * (SPOT_BYTES + ID_BYTES + STATISTICS_BYTES * set.intensities().channels()))
            as u64
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for SpotPage {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let sections = Sections::of(bytes)?;
        let mut cursor = HEADER_BYTES;
        let mut ids = Vec::with_capacity(sections.count);
        for _ in 0..sections.count {
            let raw = u32::from_le_bytes(bytes.get(cursor..cursor + ID_BYTES)?.try_into().ok()?);
            cursor += ID_BYTES;
            ids.push(ObjectId::from_raw(raw)?);
        }
        let ids = ObjectIds::checked(ids)?;
        let mut spots = Vec::with_capacity(sections.count);
        for _ in 0..sections.count {
            let record = spot_record(bytes, cursor)?;
            cursor += RECORD_BYTES;
            spots.push(record);
        }
        let mut table = Vec::with_capacity(sections.count * sections.channels);
        for _ in 0..sections.count * sections.channels {
            let cell = statistics_cell(bytes, cursor)?;
            cursor += STATISTICS_BYTES;
            table.push(cell);
        }
        Some(Self::new(Arc::new(SpotSet::new(
            sections.level,
            ids,
            spots,
            IntensityTable::new(sections.channels, table),
        ))))
    }

    fn validate(bytes: &[u8]) -> bool {
        let Some(sections) = Sections::of(bytes) else {
            return false;
        };
        let Some(ids) = scan_ids(bytes, sections.count) else {
            return false;
        };
        if ObjectIds::checked(ids).is_none() {
            return false;
        }
        let mut cursor = HEADER_BYTES + sections.count * ID_BYTES;
        for _ in 0..sections.count {
            if spot_record(bytes, cursor).is_none() {
                return false;
            }
            cursor += RECORD_BYTES;
        }
        for _ in 0..sections.count * sections.channels {
            if statistics_cell(bytes, cursor).is_none() {
                return false;
            }
            cursor += STATISTICS_BYTES;
        }
        true
    }
}

impl SpotPage {
    pub fn probe(bytes: &[u8]) -> Option<(usize, usize, ObjectIds)> {
        let sections = Sections::of(bytes)?;
        let ids = scan_ids(bytes, sections.count)?;
        let ids = ObjectIds::checked(ids)?;
        Some((sections.level, sections.channels, ids))
    }
}

fn scan_ids(bytes: &[u8], count: usize) -> Option<Vec<ObjectId>> {
    let mut cursor = HEADER_BYTES;
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        let raw = u32::from_le_bytes(bytes.get(cursor..cursor + ID_BYTES)?.try_into().ok()?);
        cursor += ID_BYTES;
        ids.push(ObjectId::from_raw(raw)?);
    }
    Some(ids)
}

struct Sections {
    level: usize,
    count: usize,
    channels: usize,
}

impl Sections {
    fn of(bytes: &[u8]) -> Option<Self> {
        let level = u32::from_le_bytes(bytes.get(0..4)?.try_into().ok()?) as usize;
        let count = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
        let channels = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
        if channels == 0 || bytes.len() != encoded_bytes(count, channels) {
            return None;
        }
        Some(Self {
            level,
            count,
            channels,
        })
    }
}

fn spot_record(bytes: &[u8], cursor: usize) -> Option<Spot> {
    let record = bytes.get(cursor..cursor + RECORD_BYTES)?;
    let read = |at: usize| {
        f32::from_le_bytes(
            record[at..at + 4]
                .try_into()
                .expect("a spot record field is aligned"),
        )
    };
    let center = [read(0), read(4), read(8)];
    let sigma = [read(12), read(16), read(20)];
    let quality = read(24);
    let group = u32::from_le_bytes(
        record[28..32]
            .try_into()
            .expect("a spot record group is aligned"),
    );
    if !center.iter().all(|value| value.is_finite())
        || !sigma.iter().all(|value| value.is_finite() && *value > 0.0)
        || !quality.is_finite()
    {
        return None;
    }
    let group = (group != u32::MAX).then_some(group);
    Some(Spot::grouped(center, sigma, quality, group))
}

fn statistics_cell(bytes: &[u8], cursor: usize) -> Option<Option<SampleStatistics>> {
    let cell = bytes.get(cursor..cursor + STATISTICS_BYTES)?;
    let read = |at: usize| {
        f32::from_le_bytes(
            cell[at..at + 4]
                .try_into()
                .expect("a statistics field is aligned"),
        )
    };
    let mean = read(0);
    let minimum = read(4);
    let maximum = read(8);
    let deviation = read(12);
    let sum = f64::from_le_bytes(
        cell[16..24]
            .try_into()
            .expect("a statistics sum is aligned"),
    );
    if mean.is_nan() {
        if minimum != 0.0 || maximum != 0.0 || deviation != 0.0 || sum != 0.0 {
            return None;
        }
        return Some(None);
    }
    if ![mean, minimum, maximum, deviation]
        .iter()
        .all(|value| value.is_finite())
        || minimum > mean
        || mean > maximum
        || deviation < 0.0
        || !sum.is_finite()
    {
        return None;
    }
    Some(Some(SampleStatistics::new(
        mean, minimum, maximum, deviation, sum,
    )))
}

fn encoded_bytes(count: usize, channels: usize) -> usize {
    HEADER_BYTES + count * (ID_BYTES + RECORD_BYTES + STATISTICS_BYTES * channels)
}
