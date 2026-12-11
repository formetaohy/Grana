use std::any::Any;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use grana_store::{Decode, Payload};

use crate::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot, SpotSet};

const RECORD_BYTES: usize = 32;
const ID_BYTES: usize = 4;
const STATISTICS_BYTES: usize = 40;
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
        let mut bytes = Vec::with_capacity(encoded_bytes(set.len(), set.intensities().channels()));
        self.encode_to(&mut bytes)
            .expect("a memory sink never fails");
        bytes
    }

    fn encode_to(&self, sink: &mut dyn Write) -> std::io::Result<()> {
        let set = self.spots.as_ref();
        let spots = set.spots();
        let intensities = set.intensities();
        let table = intensities.values();
        let mut header = [0u8; HEADER_BYTES];
        header[0..4].copy_from_slice(&(set.level() as u32).to_le_bytes());
        header[4..8].copy_from_slice(&(spots.len() as u32).to_le_bytes());
        header[8..12].copy_from_slice(&(intensities.channels() as u32).to_le_bytes());
        sink.write_all(&header)?;
        for id in set.ids().as_slice() {
            sink.write_all(&id.raw().to_le_bytes())?;
        }
        let mut record = [0u8; RECORD_BYTES];
        for spot in spots {
            let mut at = 0;
            for value in spot.center().into_iter().chain(spot.sigma()) {
                record[at..at + 4].copy_from_slice(&value.to_le_bytes());
                at += 4;
            }
            record[at..at + 4].copy_from_slice(&spot.quality().to_le_bytes());
            at += 4;
            record[at..at + 4].copy_from_slice(&spot.group().unwrap_or(u32::MAX).to_le_bytes());
            sink.write_all(&record)?;
        }
        let mut cell = [0u8; STATISTICS_BYTES];
        for statistics in table {
            match statistics {
                Some(statistics) => {
                    cell[0..8].copy_from_slice(&statistics.mean().to_le_bytes());
                    cell[8..16].copy_from_slice(&statistics.minimum().to_le_bytes());
                    cell[16..24].copy_from_slice(&statistics.maximum().to_le_bytes());
                    cell[24..32].copy_from_slice(&statistics.deviation().to_le_bytes());
                    cell[32..40].copy_from_slice(&statistics.sum().to_le_bytes());
                }
                None => {
                    cell = [0u8; STATISTICS_BYTES];
                    cell[0..8].copy_from_slice(&f64::NAN.to_le_bytes());
                }
            }
            sink.write_all(&cell)?;
        }
        Ok(())
    }

    fn stored_bytes(&self) -> u64 {
        let set = self.spots.as_ref();
        checked_encoded_bytes(set.len(), set.intensities().channels())
            .expect("a resident spot page encodes its own size") as u64
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }
}

impl Decode for SpotPage {
    fn decode(bytes: &[u8]) -> Option<Self> {
        Self::decode_reader(&mut Cursor::new(bytes), bytes.len())
    }

    fn decode_reader<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let sections = Sections::header(source, length)?;
        let mut ids = Vec::with_capacity(sections.count);
        for _ in 0..sections.count {
            let mut raw = [0u8; ID_BYTES];
            source.read_exact(&mut raw).ok()?;
            ids.push(ObjectId::from_raw(u32::from_le_bytes(raw))?);
        }
        let ids = ObjectIds::checked(ids)?;
        let mut spots = Vec::with_capacity(sections.count);
        for _ in 0..sections.count {
            let mut record = [0u8; RECORD_BYTES];
            source.read_exact(&mut record).ok()?;
            spots.push(spot_record(&record)?);
        }
        let mut table = Vec::with_capacity(sections.count * sections.channels);
        for _ in 0..sections.count * sections.channels {
            let mut cell = [0u8; STATISTICS_BYTES];
            source.read_exact(&mut cell).ok()?;
            table.push(statistics_cell(&cell)?);
        }
        Some(Self::new(Arc::new(SpotSet::new(
            sections.level,
            ids,
            spots,
            IntensityTable::new(sections.channels, table),
        ))))
    }

    fn validate<S: Read + Seek>(source: &mut S) -> bool {
        let Some(sections) = Sections::read(source) else {
            return false;
        };
        let Some(ids) = scan_ids_reader(source, sections.count) else {
            return false;
        };
        if ObjectIds::checked(ids).is_none() {
            return false;
        }
        let mut record = [0u8; RECORD_BYTES];
        for _ in 0..sections.count {
            if source.read_exact(&mut record).is_err() || spot_record(&record).is_none() {
                return false;
            }
        }
        let mut cell = [0u8; STATISTICS_BYTES];
        for _ in 0..sections.count * sections.channels {
            if source.read_exact(&mut cell).is_err() || statistics_cell(&cell).is_none() {
                return false;
            }
        }
        true
    }
}

impl SpotPage {
    pub fn encoded_len(count: usize, channels: usize) -> Option<usize> {
        checked_encoded_bytes(count, channels)
    }

    pub fn retain_spilled<S: Read>(
        source: &mut S,
        length: usize,
        keep: &[bool],
        sink: &mut dyn Write,
    ) -> Option<Vec<([f32; 3], [f32; 3])>> {
        let mut header = [0u8; HEADER_BYTES];
        source.read_exact(&mut header).ok()?;
        let level = u32::from_le_bytes(header[0..4].try_into().expect("a header word is aligned"));
        let count =
            u32::from_le_bytes(header[4..8].try_into().expect("a header word is aligned")) as usize;
        let channels =
            u32::from_le_bytes(header[8..12].try_into().expect("a header word is aligned"))
                as usize;
        if channels == 0
            || checked_encoded_bytes(count, channels) != Some(length)
            || count != keep.len()
        {
            return None;
        }
        let kept = keep.iter().filter(|kept| **kept).count();
        let mut head = [0u8; HEADER_BYTES];
        head[0..4].copy_from_slice(&level.to_le_bytes());
        head[4..8].copy_from_slice(&(kept as u32).to_le_bytes());
        head[8..12].copy_from_slice(&(channels as u32).to_le_bytes());
        sink.write_all(&head).ok()?;
        if !stream_runs(source, sink, keep, ID_BYTES) {
            return None;
        }
        let mut anchors = Vec::with_capacity(count);
        if !stream_records(source, sink, keep, &mut anchors) {
            return None;
        }
        if !stream_runs(source, sink, keep, STATISTICS_BYTES * channels) {
            return None;
        }
        Some(anchors)
    }

    pub fn probe_reader<S: Read + Seek>(source: &mut S) -> Option<(usize, usize, ObjectIds)> {
        let sections = Sections::read(source)?;
        let ids = scan_ids_reader(source, sections.count)?;
        let ids = ObjectIds::checked(ids)?;
        Some((sections.level, sections.channels, ids))
    }
}

fn stream_runs<S: Read>(source: &mut S, sink: &mut dyn Write, keep: &[bool], unit: usize) -> bool {
    let mut buffer = [0u8; 256 * 1024];
    let mut at = 0usize;
    while at < keep.len() {
        let kept = keep[at];
        let mut end = at + 1;
        while end < keep.len() && keep[end] == kept {
            end += 1;
        }
        let mut left = (end - at) * unit;
        while left > 0 {
            let take = left.min(buffer.len());
            if source.read_exact(&mut buffer[..take]).is_err() {
                return false;
            }
            if kept && sink.write_all(&buffer[..take]).is_err() {
                return false;
            }
            left -= take;
        }
        at = end;
    }
    true
}

fn stream_records<S: Read>(
    source: &mut S,
    sink: &mut dyn Write,
    keep: &[bool],
    anchors: &mut Vec<([f32; 3], [f32; 3])>,
) -> bool {
    let mut buffer = [0u8; 256 * 1024];
    let mut at = 0usize;
    while at < keep.len() {
        let kept = keep[at];
        let mut end = at + 1;
        while end < keep.len() && keep[end] == kept {
            end += 1;
        }
        let mut left = (end - at) * RECORD_BYTES;
        while left > 0 {
            let take = left.min(buffer.len());
            if source.read_exact(&mut buffer[..take]).is_err() {
                return false;
            }
            debug_assert!(take.is_multiple_of(RECORD_BYTES));
            for record in buffer[..take].as_chunks::<RECORD_BYTES>().0 {
                let read = |at: usize| {
                    f32::from_le_bytes(
                        record[at..at + 4]
                            .try_into()
                            .expect("a record field is aligned"),
                    )
                };
                anchors.push(([read(0), read(4), read(8)], [read(12), read(16), read(20)]));
            }
            if kept && sink.write_all(&buffer[..take]).is_err() {
                return false;
            }
            left -= take;
        }
        at = end;
    }
    anchors.len() == keep.len()
}

fn scan_ids_reader<S: Read + Seek>(source: &mut S, count: usize) -> Option<Vec<ObjectId>> {
    source.seek(SeekFrom::Start(HEADER_BYTES as u64)).ok()?;
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        let mut raw = [0u8; ID_BYTES];
        source.read_exact(&mut raw).ok()?;
        ids.push(ObjectId::from_raw(u32::from_le_bytes(raw))?);
    }
    Some(ids)
}

struct Sections {
    level: usize,
    count: usize,
    channels: usize,
}

impl Sections {
    fn header<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let mut header = [0u8; HEADER_BYTES];
        source.read_exact(&mut header).ok()?;
        let level = u32::from_le_bytes(header[0..4].try_into().ok()?) as usize;
        let count = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
        let channels = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
        if channels == 0 || checked_encoded_bytes(count, channels)? != length {
            return None;
        }
        Some(Self {
            level,
            count,
            channels,
        })
    }

    fn read<S: Read + Seek>(source: &mut S) -> Option<Self> {
        let length = usize::try_from(source.seek(SeekFrom::End(0)).ok()?).ok()?;
        source.seek(SeekFrom::Start(0)).ok()?;
        Self::header(source, length)
    }
}

fn spot_record(bytes: &[u8]) -> Option<Spot> {
    let record = bytes.get(..RECORD_BYTES)?;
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

fn statistics_cell(bytes: &[u8]) -> Option<Option<SampleStatistics>> {
    let cell = bytes.get(..STATISTICS_BYTES)?;
    let read = |at: usize| {
        f64::from_le_bytes(
            cell[at..at + 8]
                .try_into()
                .expect("a statistics field is aligned"),
        )
    };
    let mean = read(0);
    let minimum = read(8);
    let maximum = read(16);
    let deviation = read(24);
    let sum = read(32);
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

fn checked_encoded_bytes(count: usize, channels: usize) -> Option<usize> {
    let stride = (ID_BYTES + RECORD_BYTES).checked_add(STATISTICS_BYTES.checked_mul(channels)?)?;
    HEADER_BYTES.checked_add(count.checked_mul(stride)?)
}
