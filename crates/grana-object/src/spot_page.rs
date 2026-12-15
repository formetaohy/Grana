use std::any::Any;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use grana_store::{Decode, Payload};

use crate::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot, SpotSet};

const RECORD_BYTES: usize = 32;
const ID_BYTES: usize = 4;
const STATISTICS_BYTES: usize = 80;
const LEGACY_STATISTICS_BYTES: usize = 40;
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
        let mut bytes = Vec::with_capacity(
            encoded_bytes(set.len(), set.intensities().channels()) + 4 + set.sources().len() * 4,
        );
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
                    cell[40..48]
                        .copy_from_slice(&statistics.skewness().unwrap_or(f64::NAN).to_le_bytes());
                    cell[48..56]
                        .copy_from_slice(&statistics.kurtosis().unwrap_or(f64::NAN).to_le_bytes());
                    cell[56..64].copy_from_slice(
                        &statistics
                            .lower_quartile()
                            .unwrap_or(f64::NAN)
                            .to_le_bytes(),
                    );
                    cell[64..72]
                        .copy_from_slice(&statistics.median().unwrap_or(f64::NAN).to_le_bytes());
                    cell[72..80].copy_from_slice(
                        &statistics
                            .upper_quartile()
                            .unwrap_or(f64::NAN)
                            .to_le_bytes(),
                    );
                }
                None => {
                    cell = [0u8; STATISTICS_BYTES];
                    cell[0..8].copy_from_slice(&f64::NAN.to_le_bytes());
                }
            }
            sink.write_all(&cell)?;
        }
        sink.write_all(&u32::from(!set.sources().is_empty()).to_le_bytes())?;
        for source in set.sources() {
            sink.write_all(&source.to_le_bytes())?;
        }
        Ok(())
    }

    fn stored_bytes(&self) -> u64 {
        let set = self.spots.as_ref();
        checked_encoded_bytes_sourced(
            set.len(),
            set.intensities().channels(),
            !set.sources().is_empty(),
        )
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
            let size = if sections.legacy {
                LEGACY_STATISTICS_BYTES
            } else {
                STATISTICS_BYTES
            };
            source.read_exact(&mut cell[..size]).ok()?;
            table.push(statistics_cell(&cell[..size], sections.legacy)?);
        }
        let mut sources = Vec::new();
        if sections.tailed {
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            let flag = u32::from_le_bytes(raw);
            if sections.sourced && flag != 1 {
                return None;
            }
            if flag == 1 {
                for _ in 0..sections.count {
                    let mut raw = [0u8; 4];
                    source.read_exact(&mut raw).ok()?;
                    sources.push(u32::from_le_bytes(raw));
                }
            } else if flag != 0 {
                return None;
            }
        }
        Some(Self::new(Arc::new(
            SpotSet::new(
                sections.level,
                ids,
                spots,
                IntensityTable::new(sections.channels, table),
            )
            .with_sources(sources),
        )))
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
        let size = if sections.legacy {
            LEGACY_STATISTICS_BYTES
        } else {
            STATISTICS_BYTES
        };
        for _ in 0..sections.count * sections.channels {
            if source.read_exact(&mut cell[..size]).is_err()
                || statistics_cell(&cell[..size], sections.legacy).is_none()
            {
                return false;
            }
        }
        if sections.tailed {
            let mut raw = [0u8; 4];
            if source.read_exact(&mut raw).is_err() {
                return false;
            }
            let flag = u32::from_le_bytes(raw);
            if sections.sourced && flag != 1 {
                return false;
            }
            if flag == 1 {
                let mut tail = [0u8; ID_BYTES];
                for _ in 0..sections.count {
                    if source.read_exact(&mut tail).is_err() {
                        return false;
                    }
                }
            } else if flag != 0 {
                return false;
            }
        }
        true
    }
}

impl SpotPage {
    pub fn encoded_len(count: usize, channels: usize, sourced: bool) -> Option<usize> {
        checked_encoded_bytes_sourced(count, channels, sourced)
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
        let (legacy, sourced, tailed) = classify(count, channels, length)?;
        if channels == 0 || count != keep.len() {
            return None;
        }
        let statistics_bytes = if legacy {
            LEGACY_STATISTICS_BYTES
        } else {
            STATISTICS_BYTES
        };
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
        if !stream_runs(source, sink, keep, statistics_bytes * channels) {
            return None;
        }
        let mut held = sourced;
        if tailed {
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            held = u32::from_le_bytes(raw) == 1;
        }
        sink.write_all(&u32::from(held).to_le_bytes()).ok()?;
        if held && !stream_runs(source, sink, keep, ID_BYTES) {
            return None;
        }
        Some(anchors)
    }

    pub fn probe_reader<S: Read + Seek>(source: &mut S) -> Option<(usize, usize, ObjectIds, bool)> {
        let sections = Sections::read(source)?;
        let ids = scan_ids_reader(source, sections.count)?;
        let ids = ObjectIds::checked(ids)?;
        let sourced = if sections.tailed {
            let statistics = if sections.legacy {
                LEGACY_STATISTICS_BYTES
            } else {
                STATISTICS_BYTES
            };
            let stride = ID_BYTES + RECORD_BYTES + statistics * sections.channels;
            let at = HEADER_BYTES + sections.count * stride;
            source.seek(SeekFrom::Start(at as u64)).ok()?;
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            u32::from_le_bytes(raw) == 1
        } else {
            false
        };
        Some((sections.level, sections.channels, ids, sourced))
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
    legacy: bool,
    sourced: bool,
    tailed: bool,
}

fn classify(count: usize, channels: usize, length: usize) -> Option<(bool, bool, bool)> {
    let plain = checked_encoded_bytes(count, channels)?;
    if checked_encoded_bytes_with(count, channels, LEGACY_STATISTICS_BYTES) == Some(length) {
        return Some((true, false, false));
    }
    if plain == length {
        return Some((false, false, false));
    }
    if plain + 4 == length {
        return Some((false, false, true));
    }
    if plain + 4 + count * ID_BYTES == length {
        return Some((false, true, true));
    }
    None
}

impl Sections {
    fn header<S: Read>(source: &mut S, length: usize) -> Option<Self> {
        let mut header = [0u8; HEADER_BYTES];
        source.read_exact(&mut header).ok()?;
        let level = u32::from_le_bytes(header[0..4].try_into().ok()?) as usize;
        let count = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
        let channels = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
        if channels == 0 {
            return None;
        }
        let (legacy, sourced, tailed) = classify(count, channels, length)?;
        Some(Self {
            level,
            count,
            channels,
            legacy,
            sourced,
            tailed,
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

fn statistics_cell(bytes: &[u8], legacy: bool) -> Option<Option<SampleStatistics>> {
    let size = if legacy {
        LEGACY_STATISTICS_BYTES
    } else {
        STATISTICS_BYTES
    };
    let cell = bytes.get(..size)?;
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
    let raw = [40, 48, 56, 64, 72].map(|at| if legacy { 0.0 } else { read(at) });
    if !legacy && raw.iter().any(|value| value.is_infinite()) {
        return None;
    }
    let present = |value: f64| (!value.is_nan()).then_some(value);
    let (skewness, kurtosis, lower_quartile, median, upper_quartile) = if legacy {
        (None, None, None, None, None)
    } else {
        (
            present(raw[0]),
            present(raw[1]),
            present(raw[2]),
            present(raw[3]),
            present(raw[4]),
        )
    };
    if mean.is_nan() {
        let shape_absent = legacy || raw.iter().all(|value| *value == 0.0);
        if minimum != 0.0 || maximum != 0.0 || deviation != 0.0 || sum != 0.0 || !shape_absent {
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
    for value in [skewness, kurtosis, lower_quartile, median, upper_quartile]
        .into_iter()
        .flatten()
    {
        if !value.is_finite() {
            return None;
        }
    }
    let ordered =
        |low: Option<f64>, high: Option<f64>| low.zip(high).is_none_or(|(held, next)| held <= next);
    if ![lower_quartile, median, upper_quartile]
        .into_iter()
        .flatten()
        .all(|value| minimum <= value && value <= maximum)
        || !ordered(lower_quartile, median)
        || !ordered(median, upper_quartile)
        || !ordered(lower_quartile, upper_quartile)
    {
        return None;
    }
    Some(Some(SampleStatistics::measured(
        mean,
        minimum,
        maximum,
        deviation,
        sum,
        crate::SampleShape::new(lower_quartile, median, upper_quartile, skewness, kurtosis),
    )))
}

fn encoded_bytes(count: usize, channels: usize) -> usize {
    HEADER_BYTES + count * (ID_BYTES + RECORD_BYTES + STATISTICS_BYTES * channels)
}

fn checked_encoded_bytes(count: usize, channels: usize) -> Option<usize> {
    checked_encoded_bytes_with(count, channels, STATISTICS_BYTES)
}

fn checked_encoded_bytes_sourced(count: usize, channels: usize, sourced: bool) -> Option<usize> {
    let plain = checked_encoded_bytes(count, channels)?;
    let tail = 4usize.checked_add(if sourced {
        count.checked_mul(ID_BYTES)?
    } else {
        0
    })?;
    plain.checked_add(tail)
}

fn checked_encoded_bytes_with(
    count: usize,
    channels: usize,
    statistics_bytes: usize,
) -> Option<usize> {
    let stride = (ID_BYTES + RECORD_BYTES).checked_add(statistics_bytes.checked_mul(channels)?)?;
    HEADER_BYTES.checked_add(count.checked_mul(stride)?)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use grana_store::{Decode, Payload};

    use super::SpotPage;
    use crate::{IntensityTable, ObjectId, ObjectIds, SampleStatistics, Spot, SpotSet};

    fn measured() -> SampleStatistics {
        SampleStatistics::measured(
            12.5,
            0.0,
            40.0,
            3.25,
            500.0,
            crate::SampleShape::new(Some(6.0), Some(11.0), Some(18.0), Some(0.75), Some(-0.5)),
        )
    }

    fn spots() -> SpotSet {
        SpotSet::new(
            0,
            ObjectIds::new([ObjectId::new(1), ObjectId::new(2)]),
            vec![
                Spot::new([1.0, 2.0, 3.0], 2.0, 0.9),
                Spot::new([4.0, 5.0, 6.0], 1.5, 0.8),
            ],
            IntensityTable::new(1, vec![Some(measured()), None]),
        )
    }

    #[test]
    fn a_spot_page_round_trips_its_shape_statistics() {
        let page = SpotPage::new(Arc::new(spots()));
        let bytes = page.encode();
        let restored = SpotPage::decode(&bytes).expect("the page decodes");
        let held = restored
            .spots()
            .intensities()
            .object(0, 0)
            .expect("measured");
        assert_eq!(held.median(), Some(11.0));
        assert_eq!(held.lower_quartile(), Some(6.0));
        assert_eq!(held.upper_quartile(), Some(18.0));
        assert_eq!(held.skewness(), Some(0.75));
        assert_eq!(held.kurtosis(), Some(-0.5));
        assert_eq!(restored.spots().intensities().object(1, 0), None);
    }

    #[test]
    fn a_sourced_spot_page_round_trips_its_sources() {
        let page = SpotPage::new(Arc::new(spots().with_sources(vec![7, 9])));
        let bytes = page.encode();
        let restored = SpotPage::decode(&bytes).expect("the sourced page decodes");
        assert_eq!(restored.spots().sources(), [7, 9]);
        assert_eq!(restored.spots().source(1), Some(9));
    }

    #[test]
    fn a_legacy_spot_page_decodes_without_shape_statistics() {
        let mut bytes = Vec::new();
        let mut header = [0u8; 12];
        header[0..4].copy_from_slice(&0u32.to_le_bytes());
        header[4..8].copy_from_slice(&2u32.to_le_bytes());
        header[8..12].copy_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&header);
        for id in [1u32, 2] {
            bytes.extend_from_slice(&id.to_le_bytes());
        }
        for center in [[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0]] {
            for value in center {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            for value in [1.0f32, 1.0, 1.0] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(&0.9f32.to_le_bytes());
            bytes.extend_from_slice(&u32::MAX.to_le_bytes());
        }
        for value in [12.5f64, 0.0, 40.0, 3.25, 500.0] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut absent = [0u8; 40];
        absent[0..8].copy_from_slice(&f64::NAN.to_le_bytes());
        bytes.extend_from_slice(&absent);
        let restored = SpotPage::decode(&bytes).expect("the legacy page decodes");
        let held = restored
            .spots()
            .intensities()
            .object(0, 0)
            .expect("measured");
        assert_eq!(held.mean(), 12.5);
        assert_eq!(held.median(), None);
        assert_eq!(held.skewness(), None);
        assert_eq!(restored.spots().intensities().object(1, 0), None);
    }
}
