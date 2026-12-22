use std::path::{Path, PathBuf};

use grana_geometry::{Bounds, PackedMesh, SurfaceShape};
use grana_object::{
    IntensityTable, Occupancy, SampleStatistics, SurfaceMeasure, SurfaceStatistics, Truncation,
};
use grana_store::{Crc32, DiskCache, DiskEntry};

const MAGIC: [u8; 8] = *b"GRANASRF";
const VERSION: u32 = 1;
const HEADER: usize = 80;
const TRAILER: usize = 4;
const SUFFIX: &str = "surface";
const OCCUPANCY_MAGIC: [u8; 8] = *b"GRANAOCC";
const OCCUPANCY_VERSION: u32 = 1;
const OCCUPANCY_SUFFIX: &str = "occupancy";
const DISK_BUDGET: u64 = 4 << 30;
const DISK_RETAIN: u64 = 3 << 30;
const OVERRIDE: &str = "GRANA_SURFACE_CACHE";
const EMPTY: u8 = 0;
const TRACED: u8 = 1;
const LABEL_BYTES: usize = size_of::<u32>();
const STATISTICS_BYTES: usize = 110;
const SAMPLE_BYTES: usize = 80;

#[derive(Clone, Copy)]
pub(crate) struct Key {
    pub context: u64,
    pub channel: usize,
    pub time: u32,
    pub source: u64,
}

pub(crate) enum Record {
    Empty,
    Surface {
        mesh: PackedMesh,
        labels: Vec<u32>,
        objects: Vec<SurfaceStatistics>,
        intensities: IntensityTable,
    },
}

pub(crate) struct Store {
    disk: DiskCache,
    namespace: u64,
    geometry: u64,
}

impl Store {
    pub(crate) fn open(
        root: &Path,
        namespace: u64,
        geometry: u64,
    ) -> Result<Self, grana_base::fault::Fault> {
        Ok(Self {
            disk: DiskCache::open(root, DISK_BUDGET, DISK_RETAIN)
                .map_err(|error| grana_base::fault::Fault::external(error.to_string()))?,
            namespace,
            geometry,
        })
    }

    pub(crate) fn load_occupancy(&self, key: Key, depth: u32) -> Option<Vec<u8>> {
        let bytes = self.disk.load(&self.occupancy_entry(key))?;
        if bytes.len() < HEADER + TRAILER {
            return None;
        }
        let head = &bytes[..HEADER];
        let channel32 = u32::try_from(key.channel).ok()?;
        let length = usize::try_from(read_u64(head, 56)).ok()?;
        let matches = head[0..8] == OCCUPANCY_MAGIC
            && read_u32(head, 8) == OCCUPANCY_VERSION
            && read_u64(head, 12) == self.namespace
            && read_u64(head, 20) == self.geometry
            && read_u64(head, 28) == key.context
            && read_u32(head, 36) == channel32
            && read_u32(head, 40) == key.time
            && read_u32(head, 44) == depth
            && read_u64(head, 48) == key.source
            && length == depth as usize
            && head[64..HEADER] == [0; 16];
        if !matches {
            return None;
        }
        let payload = &bytes[HEADER..bytes.len() - TRAILER];
        if payload.len() != length {
            return None;
        }
        let stored = read_u32(&bytes[bytes.len() - TRAILER..], 0);
        if stored != crc(head, payload) {
            return None;
        }
        Some(payload.to_vec())
    }

    pub(crate) fn save_occupancy(&self, key: Key, depth: u32, planes: &[u8]) {
        assert_eq!(
            planes.len(),
            depth as usize,
            "an occupancy summary covers every plane of its volume"
        );
        let mut head = [0u8; HEADER];
        head[0..8].copy_from_slice(&OCCUPANCY_MAGIC);
        write_u32(&mut head, 8, OCCUPANCY_VERSION);
        write_u64(&mut head, 12, self.namespace);
        write_u64(&mut head, 20, self.geometry);
        write_u64(&mut head, 28, key.context);
        write_u32(
            &mut head,
            36,
            u32::try_from(key.channel).expect("a dataset holds fewer than 4G channels"),
        );
        write_u32(&mut head, 40, key.time);
        write_u32(&mut head, 44, depth);
        write_u64(&mut head, 48, key.source);
        write_u64(&mut head, 56, planes.len() as u64);
        let stored = crc(&head, planes);
        let mut bytes = Vec::with_capacity(HEADER + planes.len() + TRAILER);
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(planes);
        bytes.extend_from_slice(&stored.to_le_bytes());
        if let Err(error) = self.disk.save(&self.occupancy_entry(key), &bytes) {
            grana_base::error!(target: "grana::surface", %error, "failed to write the occupancy cache");
        }
    }

    pub(crate) fn load(&self, key: Key) -> Option<Record> {
        let bytes = self.disk.load(&self.entry(key))?;
        if bytes.len() < HEADER + TRAILER {
            return None;
        }
        let head = &bytes[..HEADER];
        let channel32 = u32::try_from(key.channel).ok()?;
        let kind = head[44];
        let matches = head[0..8] == MAGIC
            && read_u32(head, 8) == VERSION
            && read_u64(head, 12) == self.namespace
            && read_u64(head, 20) == self.geometry
            && read_u64(head, 28) == key.context
            && read_u32(head, 36) == channel32
            && read_u32(head, 40) == key.time
            && head[45..48] == [0; 3]
            && read_u64(head, 48) == key.source
            && head[76..HEADER] == [0; 4]
            && matches!(kind, EMPTY | TRACED);
        if !matches {
            return None;
        }
        let mesh_length = usize::try_from(read_u64(head, 56)).ok()?;
        let objects_count = usize::try_from(read_u64(head, 64)).ok()?;
        let channels = usize::try_from(read_u32(head, 72)).ok()?;
        if kind == TRACED && channels == 0 {
            return None;
        }
        let payload = &bytes[HEADER..bytes.len() - TRAILER];
        let fixed =
            mesh_length.checked_add(objects_count.checked_mul(LABEL_BYTES + STATISTICS_BYTES)?)?;
        let slots = objects_count.checked_mul(channels)?;
        let minimum = fixed.checked_add(slots)?;
        if payload.len() < minimum {
            return None;
        }
        let stored = read_u32(&bytes[bytes.len() - TRAILER..], 0);
        if stored != crc(head, payload) {
            return None;
        }
        if kind == EMPTY {
            return (mesh_length == 0 && objects_count == 0 && channels == 0 && payload.is_empty())
                .then_some(Record::Empty);
        }
        let (mesh, rest) = payload.split_at(mesh_length);
        let mesh = PackedMesh::from_bytes(mesh)?;
        if mesh.object_count() != objects_count || mesh.object_count() == 0 {
            return None;
        }
        let (raw_labels, rest) = rest.split_at(objects_count.checked_mul(LABEL_BYTES)?);
        let mut labels = Vec::with_capacity(objects_count);
        for label in raw_labels.as_chunks::<LABEL_BYTES>().0 {
            labels.push(u32::from_le_bytes([label[0], label[1], label[2], label[3]]));
        }
        let (raw_objects, rest) = rest.split_at(objects_count.checked_mul(STATISTICS_BYTES)?);
        let mut objects = Vec::with_capacity(objects_count);
        for object in raw_objects.as_chunks::<STATISTICS_BYTES>().0 {
            objects.push(statistics(object)?);
        }
        let mut values = Vec::with_capacity(slots);
        let mut at = 0usize;
        for _ in 0..slots {
            let present = *rest.get(at)?;
            at += 1;
            values.push(match present {
                0 => None,
                1 => {
                    let end = at.checked_add(SAMPLE_BYTES)?;
                    let sample = sample_statistics(rest.get(at..end)?)?;
                    at = end;
                    Some(sample)
                }
                _ => return None,
            });
        }
        if at != rest.len() {
            return None;
        }
        Some(Record::Surface {
            mesh,
            labels,
            objects,
            intensities: IntensityTable::new(channels, values),
        })
    }

    pub(crate) fn save_empty(&self, key: Key) {
        self.save(key, EMPTY, &[], 0, 0, 0);
    }

    pub(crate) fn save_surface(
        &self,
        key: Key,
        mesh: &PackedMesh,
        labels: &[u32],
        objects: &[SurfaceStatistics],
        intensities: &IntensityTable,
    ) {
        assert_eq!(
            labels.len(),
            mesh.object_count(),
            "a traced surface names one source label per object"
        );
        assert_eq!(
            objects.len(),
            mesh.object_count(),
            "a traced surface names one measurement per object"
        );
        assert_eq!(
            intensities.objects(),
            objects.len(),
            "a traced surface measures every object in every channel"
        );
        let mesh = mesh.to_bytes();
        let mut payload =
            Vec::with_capacity(mesh.len() + objects.len() * (LABEL_BYTES + STATISTICS_BYTES));
        payload.extend_from_slice(&mesh);
        for label in labels {
            payload.extend_from_slice(&label.to_le_bytes());
        }
        for object in objects {
            write_statistics(&mut payload, *object);
        }
        for value in intensities.values() {
            match value {
                Some(sample) => {
                    payload.push(1);
                    write_sample(&mut payload, *sample);
                }
                None => payload.push(0),
            }
        }
        self.save(
            key,
            TRACED,
            &payload,
            mesh.len() as u64,
            objects.len() as u64,
            intensities.channels() as u32,
        );
    }

    fn save(
        &self,
        key: Key,
        kind: u8,
        payload: &[u8],
        mesh_length: u64,
        objects: u64,
        channels: u32,
    ) {
        let mut head = [0u8; HEADER];
        head[0..8].copy_from_slice(&MAGIC);
        write_u32(&mut head, 8, VERSION);
        write_u64(&mut head, 12, self.namespace);
        write_u64(&mut head, 20, self.geometry);
        write_u64(&mut head, 28, key.context);
        write_u32(
            &mut head,
            36,
            u32::try_from(key.channel).expect("a dataset holds fewer than 4G channels"),
        );
        write_u32(&mut head, 40, key.time);
        head[44] = kind;
        write_u64(&mut head, 48, key.source);
        write_u64(&mut head, 56, mesh_length);
        write_u64(&mut head, 64, objects);
        write_u32(&mut head, 72, channels);
        let stored = crc(&head, payload);
        let mut bytes = Vec::with_capacity(HEADER + payload.len() + TRAILER);
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(payload);
        bytes.extend_from_slice(&stored.to_le_bytes());
        if let Err(error) = self.disk.save(&self.entry(key), &bytes) {
            grana_base::error!(target: "grana::surface", %error, "failed to write the surface disk cache");
        }
    }

    fn entry(&self, key: Key) -> DiskEntry {
        self.entry_with_suffix(key, SUFFIX)
    }

    fn occupancy_entry(&self, key: Key) -> DiskEntry {
        self.entry_with_suffix(key, OCCUPANCY_SUFFIX)
    }

    fn entry_with_suffix(&self, key: Key, suffix: &str) -> DiskEntry {
        DiskEntry::new(
            format!("{:016x}-{:016x}", self.namespace, self.geometry),
            format!(
                "{:016x}-{:016x}-{:04x}-{:08x}.{suffix}",
                key.source, key.context, key.channel, key.time
            ),
        )
    }
}

fn statistics(bytes: &[u8]) -> Option<SurfaceStatistics> {
    let voxel_count = read_u64(bytes, 0);
    let volume = f64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let area = f64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let centroid = [0, 1, 2].map(|axis| read_f32(bytes, 24 + axis * 4));
    let low = [0, 1, 2].map(|axis| read_f32(bytes, 36 + axis * 4));
    let high = [0, 1, 2].map(|axis| read_f32(bytes, 48 + axis * 4));
    let truncation = match bytes[60] {
        0 => Truncation::Complete,
        1 => Truncation::Truncated,
        _ => return None,
    };
    let enclosed = f64::from_le_bytes(bytes[61..69].try_into().ok()?);
    let shape = match bytes[69] {
        0 => None,
        1 => {
            let axes = [0, 1, 2].map(|axis| read_f64(bytes, 70 + axis * 8));
            let diameter = read_f64(bytes, 94);
            let hull_volume = read_f64(bytes, 102);
            let valid = axes.iter().all(|axis| axis.is_finite() && *axis >= 0.0)
                && axes[0] >= axes[1]
                && axes[1] >= axes[2]
                && diameter.is_finite()
                && diameter >= 0.0
                && hull_volume.is_finite()
                && hull_volume >= 0.0;
            valid.then(|| SurfaceShape::new(axes, diameter, hull_volume))
        }
        _ => return None,
    };
    if voxel_count == 0
        || !volume.is_finite()
        || volume <= 0.0
        || !area.is_finite()
        || area <= 0.0
        || !enclosed.is_finite()
        || enclosed < 0.0
        || centroid
            .iter()
            .chain(low.iter())
            .chain(high.iter())
            .any(|value| !value.is_finite())
        || (0..3).any(|axis| low[axis] > high[axis])
        || (bytes[69] == 1 && shape.is_none())
    {
        return None;
    }
    Some(SurfaceStatistics::new(
        Occupancy::new(voxel_count, volume),
        SurfaceMeasure::new(area, enclosed),
        centroid,
        Bounds::new(low, high),
        shape,
        truncation,
    ))
}

fn sample_statistics(bytes: &[u8]) -> Option<SampleStatistics> {
    let mean = read_f64(bytes, 0);
    let minimum = read_f64(bytes, 8);
    let maximum = read_f64(bytes, 16);
    let deviation = read_f64(bytes, 24);
    let sum = read_f64(bytes, 32);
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
    let shape = |at: usize| {
        let value = read_f64(bytes, at);
        if value.is_nan() {
            Some(None)
        } else if value.is_finite() {
            Some(Some(value))
        } else {
            None
        }
    };
    let skewness = shape(40)?;
    let kurtosis = shape(48)?;
    let lower_quartile = shape(56)?;
    let median = shape(64)?;
    let upper_quartile = shape(72)?;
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
    Some(SampleStatistics::measured(
        mean,
        minimum,
        maximum,
        deviation,
        sum,
        grana_object::SampleShape::new(lower_quartile, median, upper_quartile, skewness, kurtosis),
    ))
}

fn write_sample(payload: &mut Vec<u8>, sample: SampleStatistics) {
    for value in [
        sample.mean(),
        sample.minimum(),
        sample.maximum(),
        sample.deviation(),
        sample.sum(),
        sample.skewness().unwrap_or(f64::NAN),
        sample.kurtosis().unwrap_or(f64::NAN),
        sample.lower_quartile().unwrap_or(f64::NAN),
        sample.median().unwrap_or(f64::NAN),
        sample.upper_quartile().unwrap_or(f64::NAN),
    ] {
        payload.extend_from_slice(&value.to_le_bytes());
    }
}

fn write_statistics(payload: &mut Vec<u8>, statistics: SurfaceStatistics) {
    payload.extend_from_slice(&statistics.voxel_count().to_le_bytes());
    payload.extend_from_slice(&statistics.volume().to_le_bytes());
    payload.extend_from_slice(&statistics.area().to_le_bytes());
    for value in statistics.centroid() {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    for value in statistics.bounds().min() {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    for value in statistics.bounds().max() {
        payload.extend_from_slice(&value.to_le_bytes());
    }
    payload.push(match statistics.truncation() {
        Truncation::Complete => 0,
        Truncation::Truncated => 1,
    });
    payload.extend_from_slice(&statistics.enclosed().to_le_bytes());
    match statistics.shape() {
        Some(shape) => {
            payload.push(1);
            for axis in shape.axes() {
                payload.extend_from_slice(&axis.to_le_bytes());
            }
            payload.extend_from_slice(&shape.diameter().to_le_bytes());
            payload.extend_from_slice(&shape.hull_volume().to_le_bytes());
        }
        None => {
            payload.push(0);
            payload.extend_from_slice(&[0u8; 40]);
        }
    }
}

pub(crate) fn default_root() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os(OVERRIDE) {
        let root = PathBuf::from(value);
        return (!root.as_os_str().is_empty()).then_some(root);
    }
    grana_base::dir::cache().map(|root| root.join("surface"))
}

pub(crate) fn clear(root: &Path) -> std::io::Result<u64> {
    DiskCache::clear(root)
}

fn crc(head: &[u8], payload: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(head);
    crc.update(payload);
    crc.finish()
}

fn read_f32(bytes: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_f64(bytes: &[u8], at: usize) -> f64 {
    f64::from_le_bytes(
        bytes[at..at + 8]
            .try_into()
            .expect("a stored f64 spans eight bytes"),
    )
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
        bytes[at + 4],
        bytes[at + 5],
        bytes[at + 6],
        bytes[at + 7],
    ])
}

fn write_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
