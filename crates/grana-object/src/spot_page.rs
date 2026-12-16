use std::any::Any;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::Arc;

use grana_store::{Decode, Payload};

use crate::{IntensityTable, ObjectId, ObjectIds, Polygon, SampleStatistics, Spot, SpotSet};

const RECORD_BYTES: usize = 32;
const ID_BYTES: usize = 4;
const STATISTICS_BYTES: usize = 80;
const LEGACY_STATISTICS_BYTES: usize = 40;
const HEADER_BYTES: usize = 12;
const POLYGON_MAGIC: &[u8; 4] = b"GRNP";
const POLYGON_VERSION: u32 = 1;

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
            encoded_bytes(set.len(), set.intensities().channels())
                + 4
                + set.sources().len() * 4
                + polygon_trailer_bytes(set.polygons()),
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
        if !set.polygons().is_empty() {
            sink.write_all(POLYGON_MAGIC)?;
            sink.write_all(&POLYGON_VERSION.to_le_bytes())?;
            for entry in set.polygons() {
                match entry {
                    None => sink.write_all(&[0])?,
                    Some(polygon) => {
                        sink.write_all(&[1])?;
                        sink.write_all(&(polygon.parts().len() as u32).to_le_bytes())?;
                        for rings in polygon.parts() {
                            sink.write_all(&(rings.len() as u32).to_le_bytes())?;
                            for ring in rings {
                                sink.write_all(&(ring.len() as u32).to_le_bytes())?;
                                for point in ring {
                                    sink.write_all(&point[0].to_le_bytes())?;
                                    sink.write_all(&point[1].to_le_bytes())?;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn stored_bytes(&self) -> u64 {
        let set = self.spots.as_ref();
        (checked_encoded_bytes_sourced(
            set.len(),
            set.intensities().channels(),
            !set.sources().is_empty(),
        )
        .expect("a resident spot page encodes its own size")
            + polygon_trailer_bytes(set.polygons())) as u64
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
        let size = if sections.legacy {
            LEGACY_STATISTICS_BYTES
        } else {
            STATISTICS_BYTES
        };
        let mut table = Vec::with_capacity(sections.count * sections.channels);
        for _ in 0..sections.count * sections.channels {
            let mut cell = [0u8; STATISTICS_BYTES];
            source.read_exact(&mut cell[..size]).ok()?;
            table.push(statistics_cell(&cell[..size], sections.legacy)?);
        }
        let mut consumed =
            HEADER_BYTES + sections.count * (ID_BYTES + RECORD_BYTES + size * sections.channels);
        if consumed > length {
            return None;
        }
        let mut sources = Vec::new();
        if consumed < length {
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            consumed += 4;
            let flag = u32::from_le_bytes(raw);
            if flag == 1 {
                if consumed + sections.count * ID_BYTES > length {
                    return None;
                }
                for _ in 0..sections.count {
                    let mut raw = [0u8; 4];
                    source.read_exact(&mut raw).ok()?;
                    sources.push(u32::from_le_bytes(raw));
                }
                consumed += sections.count * ID_BYTES;
            } else if flag != 0 {
                return None;
            }
        }
        let polygons = if consumed < length {
            let remaining = length - consumed;
            let mut bytes = vec![0u8; remaining];
            source.read_exact(&mut bytes).ok()?;
            parse_polygons(&bytes, sections.count)?
        } else {
            Vec::new()
        };
        Some(Self::new(Arc::new(
            SpotSet::new(
                sections.level,
                ids,
                spots,
                IntensityTable::new(sections.channels, table),
            )
            .with_sources(sources)
            .with_polygons(polygons),
        )))
    }

    fn validate<S: Read + Seek>(source: &mut S) -> bool {
        let length = match source.seek(SeekFrom::End(0)) {
            Ok(length) => match usize::try_from(length) {
                Ok(length) => length,
                Err(_) => return false,
            },
            Err(_) => return false,
        };
        if source.seek(SeekFrom::Start(0)).is_err() {
            return false;
        }
        let Some(sections) = Sections::header(source, length) else {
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
        let mut consumed =
            HEADER_BYTES + sections.count * (ID_BYTES + RECORD_BYTES + size * sections.channels);
        if consumed > length {
            return false;
        }
        if consumed < length {
            let mut raw = [0u8; 4];
            if source.read_exact(&mut raw).is_err() {
                return false;
            }
            consumed += 4;
            let flag = u32::from_le_bytes(raw);
            if flag == 1 {
                if consumed + sections.count * ID_BYTES > length {
                    return false;
                }
                let mut tail = [0u8; ID_BYTES];
                for _ in 0..sections.count {
                    if source.read_exact(&mut tail).is_err() {
                        return false;
                    }
                }
                consumed += sections.count * ID_BYTES;
            } else if flag != 0 {
                return false;
            }
        }
        if consumed < length {
            let mut bytes = vec![0u8; length - consumed];
            if source.read_exact(&mut bytes).is_err() {
                return false;
            }
            if parse_polygons(&bytes, sections.count).is_none() {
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
        let sections = Sections::header(source, length)?;
        if sections.channels == 0 || sections.count != keep.len() {
            return None;
        }
        let statistics_bytes = if sections.legacy {
            LEGACY_STATISTICS_BYTES
        } else {
            STATISTICS_BYTES
        };
        let kept = keep.iter().filter(|kept| **kept).count();
        let mut head = [0u8; HEADER_BYTES];
        head[0..4].copy_from_slice(&(sections.level as u32).to_le_bytes());
        head[4..8].copy_from_slice(&(kept as u32).to_le_bytes());
        head[8..12].copy_from_slice(&(sections.channels as u32).to_le_bytes());
        sink.write_all(&head).ok()?;
        if !stream_runs(source, sink, keep, ID_BYTES) {
            return None;
        }
        let mut anchors = Vec::with_capacity(sections.count);
        if !stream_records(source, sink, keep, &mut anchors) {
            return None;
        }
        if !stream_runs(source, sink, keep, statistics_bytes * sections.channels) {
            return None;
        }
        let mut consumed = HEADER_BYTES
            + sections.count * (ID_BYTES + RECORD_BYTES + statistics_bytes * sections.channels);
        if consumed > length {
            return None;
        }
        let mut held = false;
        if consumed < length {
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            consumed += 4;
            let flag = u32::from_le_bytes(raw);
            if flag > 1 {
                return None;
            }
            held = flag == 1;
            if held {
                if consumed + sections.count * ID_BYTES > length {
                    return None;
                }
                consumed += sections.count * ID_BYTES;
            }
        }
        if consumed < length {
            return None;
        }
        sink.write_all(&u32::from(held).to_le_bytes()).ok()?;
        if held && !stream_runs(source, sink, keep, ID_BYTES) {
            return None;
        }
        Some(anchors)
    }

    pub fn probe_reader<S: Read + Seek>(
        source: &mut S,
    ) -> Option<(usize, usize, ObjectIds, bool, bool)> {
        let length = usize::try_from(source.seek(SeekFrom::End(0)).ok()?).ok()?;
        source.seek(SeekFrom::Start(0)).ok()?;
        let sections = Sections::header(source, length)?;
        let ids = scan_ids_reader(source, sections.count)?;
        let ids = ObjectIds::checked(ids)?;
        let statistics = if sections.legacy {
            LEGACY_STATISTICS_BYTES
        } else {
            STATISTICS_BYTES
        };
        let stride = ID_BYTES + RECORD_BYTES + statistics * sections.channels;
        let mut consumed = HEADER_BYTES + sections.count.checked_mul(stride)?;
        if consumed > length {
            return None;
        }
        let mut sourced = false;
        if consumed < length {
            source.seek(SeekFrom::Start(consumed as u64)).ok()?;
            let mut raw = [0u8; 4];
            source.read_exact(&mut raw).ok()?;
            consumed += 4;
            let flag = u32::from_le_bytes(raw);
            if flag > 1 {
                return None;
            }
            sourced = flag == 1;
            if sourced {
                consumed = consumed.checked_add(sections.count * ID_BYTES)?;
                if consumed > length {
                    return None;
                }
            }
        }
        let polygons = consumed < length;
        Some((sections.level, sections.channels, ids, sourced, polygons))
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
        let legacy =
            checked_encoded_bytes_with(count, channels, LEGACY_STATISTICS_BYTES) == Some(length);
        if !legacy && length < checked_encoded_bytes(count, channels)? {
            return None;
        }
        Some(Self {
            level,
            count,
            channels,
            legacy,
        })
    }
}

fn polygon_trailer_bytes(polygons: &[Option<Polygon>]) -> usize {
    if polygons.is_empty() {
        return 0;
    }
    let mut size = 8usize;
    for entry in polygons {
        size += 1;
        if let Some(polygon) = entry {
            size += 4;
            for rings in polygon.parts() {
                size += 4;
                for ring in rings {
                    size += 4 + ring.len() * 8;
                }
            }
        }
    }
    size
}

struct ByteCursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> ByteCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self
            .offset
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())?;
        let held = &self.bytes[self.offset..end];
        self.offset = end;
        Some(held)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes form a u32"),
        ))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes form an f32"),
        ))
    }
}

fn parse_polygons(bytes: &[u8], count: usize) -> Option<Vec<Option<Polygon>>> {
    let mut cursor = ByteCursor::new(bytes);
    if cursor.take(4)? != POLYGON_MAGIC {
        return None;
    }
    if cursor.u32()? != POLYGON_VERSION {
        return None;
    }
    let mut held = Vec::new();
    for _ in 0..count {
        match cursor.u8()? {
            0 => held.push(None),
            1 => {
                let parts = cursor.u32()? as usize;
                if parts == 0 || parts > cursor.remaining() / 8 {
                    return None;
                }
                let mut built = Vec::with_capacity(parts);
                for _ in 0..parts {
                    let rings = cursor.u32()? as usize;
                    if rings == 0 || rings > cursor.remaining() / 16 {
                        return None;
                    }
                    let mut built_rings = Vec::with_capacity(rings);
                    for _ in 0..rings {
                        let points = cursor.u32()? as usize;
                        if points < 3 || points > cursor.remaining() / 8 {
                            return None;
                        }
                        let mut ring = Vec::with_capacity(points);
                        for _ in 0..points {
                            let x = cursor.f32()?;
                            let y = cursor.f32()?;
                            if !x.is_finite() || !y.is_finite() {
                                return None;
                            }
                            ring.push([x, y]);
                        }
                        built_rings.push(ring);
                    }
                    built.push(built_rings);
                }
                held.push(Some(Polygon::new(built)));
            }
            _ => return None,
        }
    }
    if cursor.offset != bytes.len() {
        return None;
    }
    Some(held)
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
    fn a_spot_page_round_trips_polygon_contours() {
        let polygon = crate::Polygon::new(vec![vec![vec![
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 1.0],
            [0.0, 1.0],
        ]]]);
        let set = spots().with_polygons(vec![Some(polygon.clone()), None]);
        let page = SpotPage::new(Arc::new(set));
        let bytes = page.encode();
        assert_eq!(bytes.len() as u64, page.stored_bytes());
        let restored = SpotPage::decode(&bytes).expect("the polygon page decodes");
        assert_eq!(restored.spots().polygons(), [Some(polygon), None]);
        assert!(SpotPage::validate(&mut std::io::Cursor::new(
            bytes.as_slice()
        )));
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(
            SpotPage::decode(&truncated).is_none(),
            "a truncated polygon trailer does not decode"
        );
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
