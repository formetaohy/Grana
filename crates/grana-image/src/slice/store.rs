use std::path::{Path, PathBuf};

use grana_store::{Crc32, DiskCache, DiskEntry};
use grana_volume::{VoxelData, VoxelFormat};

use crate::slice::Key;

const MAGIC: [u8; 8] = *b"GRANAMIP";
const VERSION: u32 = 1;
const HEADER: usize = 80;
const TRAILER: usize = 4;
const SUFFIX: &str = "slice";
const HOLLOW_MAGIC: [u8; 8] = *b"GRANAHOL";
const HOLLOW_HEADER: usize = 64;
const DISK_BUDGET: u64 = 4 << 30;
const DISK_RETAIN: u64 = 3 << 30;
const OVERRIDE: &str = "GRANA_PYRAMID_CACHE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) format: VoxelFormat,
}

pub(crate) struct Store {
    disk: DiskCache,
}

impl Store {
    pub(crate) fn open(root: &Path) -> Result<Self, grana_store::Error> {
        Ok(Self {
            disk: DiskCache::open(root, DISK_BUDGET, DISK_RETAIN)?,
        })
    }

    pub(crate) fn load(&self, key: Key, shape: Shape, stamp: u64) -> Option<VoxelData> {
        let entry = entry(key);
        let bytes = self.disk.load(&entry)?;
        if !intact(&bytes, key, shape, stamp) {
            self.disk.discard(&entry);
            return None;
        }
        let payload = &bytes[HEADER..bytes.len() - TRAILER];
        Some(VoxelData::from_le_bytes(shape.format, payload))
    }

    pub(crate) fn save(&self, key: Key, shape: Shape, stamp: u64, data: &VoxelData) {
        let payload = data.to_le_bytes();
        let mut head = [0u8; HEADER];
        head[0..8].copy_from_slice(&MAGIC);
        write_u32(&mut head, 8, VERSION);
        write_u64(&mut head, 12, key.namespace);
        write_u32(&mut head, 20, key.level);
        write_u32(&mut head, 24, key.time);
        write_u32(&mut head, 28, key.channel);
        write_u32(&mut head, 32, key.z);
        write_u32(&mut head, 36, shape.width);
        write_u32(&mut head, 40, shape.height);
        head[44] = shape.format.code();
        write_u64(&mut head, 48, stamp);
        write_u64(&mut head, 56, payload.len() as u64);
        let stored = crc(&head, &payload);
        let mut bytes = Vec::with_capacity(HEADER + payload.len() + TRAILER);
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(&payload);
        bytes.extend_from_slice(&stored.to_le_bytes());
        if let Err(error) = self.disk.save(&entry(key), &bytes) {
            grana_log::error!(target: "grana::image", %error, "failed to write the pyramid slice cache");
        }
    }

    pub(crate) fn has_hollow(&self, namespace: u64, level: u32, time: u32) -> bool {
        self.disk
            .load(&hollow_entry(namespace, level, time))
            .is_some()
    }

    pub(crate) fn load_hollow(
        &self,
        namespace: u64,
        level: u32,
        time: u32,
        stamp: u64,
        words: usize,
    ) -> Option<Vec<u64>> {
        let entry = hollow_entry(namespace, level, time);
        let bytes = self.disk.load(&entry)?;
        if !intact_hollow(&bytes, namespace, level, time, stamp, words) {
            self.disk.discard(&entry);
            return None;
        }
        let payload = &bytes[HOLLOW_HEADER..bytes.len() - TRAILER];
        Some(
            payload
                .as_chunks::<8>()
                .0
                .iter()
                .map(|chunk| u64::from_le_bytes(*chunk))
                .collect(),
        )
    }

    pub(crate) fn save_hollow(
        &self,
        namespace: u64,
        level: u32,
        time: u32,
        stamp: u64,
        bricks: u64,
        words: &[u64],
    ) {
        let mut head = [0u8; HOLLOW_HEADER];
        head[0..8].copy_from_slice(&HOLLOW_MAGIC);
        write_u32(&mut head, 8, VERSION);
        write_u32(&mut head, 12, level);
        write_u32(&mut head, 16, time);
        write_u32(
            &mut head,
            20,
            u32::try_from(words.len()).expect("a hollow grid holds fewer than 4G words"),
        );
        write_u64(&mut head, 24, namespace);
        write_u64(&mut head, 32, stamp);
        write_u64(&mut head, 40, bricks);
        let mut payload = Vec::with_capacity(words.len() * 8);
        for word in words {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        let stored = crc(&head, &payload);
        let mut bytes = Vec::with_capacity(HOLLOW_HEADER + payload.len() + TRAILER);
        bytes.extend_from_slice(&head);
        bytes.extend_from_slice(&payload);
        bytes.extend_from_slice(&stored.to_le_bytes());
        if let Err(error) = self
            .disk
            .save(&hollow_entry(namespace, level, time), &bytes)
        {
            grana_log::error!(target: "grana::image", %error, "failed to write the hollow brick cache");
        }
    }
}

fn entry(key: Key) -> DiskEntry {
    DiskEntry::new(
        format!("{:016x}-{:02x}", key.namespace, key.level),
        format!(
            "{:08x}-{:04x}-{:08x}.{SUFFIX}",
            key.time, key.channel, key.z
        ),
    )
}

pub(crate) fn default_root() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os(OVERRIDE) {
        let root = PathBuf::from(value);
        return (!root.as_os_str().is_empty()).then_some(root);
    }
    grana_dir::cache().map(|root| root.join("pyramid"))
}

pub(crate) fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
    }
    hash
}

pub(crate) fn clear(root: &Path) -> std::io::Result<u64> {
    DiskCache::clear(root)
}

fn intact(bytes: &[u8], key: Key, shape: Shape, stamp: u64) -> bool {
    if bytes.len() < HEADER + TRAILER {
        return false;
    }
    let head = &bytes[..HEADER];
    let length = read_u64(head, 56);
    let matches = head[0..8] == MAGIC
        && read_u32(head, 8) == VERSION
        && read_u64(head, 12) == key.namespace
        && read_u32(head, 20) == key.level
        && read_u32(head, 24) == key.time
        && read_u32(head, 28) == key.channel
        && read_u32(head, 32) == key.z
        && read_u32(head, 36) == shape.width
        && read_u32(head, 40) == shape.height
        && head[44] == shape.format.code()
        && read_u64(head, 48) == stamp
        && length == u64::from(shape.width) * u64::from(shape.height) * shape.format.bytes() as u64;
    if !matches {
        return false;
    }
    let payload = &bytes[HEADER..bytes.len() - TRAILER];
    if payload.len() as u64 != length {
        return false;
    }
    let stored = read_u32(&bytes[bytes.len() - TRAILER..], 0);
    stored == crc(head, payload)
}

fn hollow_entry(namespace: u64, level: u32, time: u32) -> DiskEntry {
    DiskEntry::new(
        format!("{:016x}-{:02x}", namespace, level),
        format!("{time:08x}.hollow"),
    )
}

fn intact_hollow(
    bytes: &[u8],
    namespace: u64,
    level: u32,
    time: u32,
    stamp: u64,
    words: usize,
) -> bool {
    if bytes.len() < HOLLOW_HEADER + TRAILER {
        return false;
    }
    let head = &bytes[..HOLLOW_HEADER];
    let bricks = read_u64(head, 40);
    let matches = head[0..8] == HOLLOW_MAGIC
        && read_u32(head, 8) == VERSION
        && read_u32(head, 12) == level
        && read_u32(head, 16) == time
        && read_u32(head, 20) as usize == words
        && read_u64(head, 24) == namespace
        && read_u64(head, 32) == stamp
        && bricks > 0
        && bricks.div_ceil(64) as usize == words;
    if !matches {
        return false;
    }
    let payload = &bytes[HOLLOW_HEADER..bytes.len() - TRAILER];
    if payload.len() != words * 8 {
        return false;
    }
    let stored = read_u32(&bytes[bytes.len() - TRAILER..], 0);
    stored == crc(head, payload)
}

fn crc(head: &[u8], payload: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(head);
    crc.update(payload);
    crc.finish()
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("grana-hollow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the fixture directory is created");
        path
    }

    #[test]
    fn a_hollow_grid_round_trips_under_its_stamp() {
        let root = directory("roundtrip");
        let store = Store::open(&root).expect("the store opens");
        let words = [0b1011u64, 0x1_0000_0001, 7];
        store.save_hollow(41, 2, 3, 99, 180, &words);
        assert_eq!(
            store.load_hollow(41, 2, 3, 99, 3),
            Some(words.to_vec()),
            "the grid the cache saved is the grid it returns"
        );
    }

    #[test]
    fn a_hollow_grid_under_another_stamp_is_discarded() {
        let root = directory("stamp");
        let store = Store::open(&root).expect("the store opens");
        store.save_hollow(41, 2, 3, 99, 64, &[0xff]);
        assert_eq!(
            store.load_hollow(41, 2, 3, 100, 1),
            None,
            "a grid stamped over different data must not be trusted"
        );
        assert_eq!(
            store.load_hollow(41, 2, 3, 99, 1),
            None,
            "the discarded grid stays discarded"
        );
    }

    #[test]
    fn a_corrupted_hollow_grid_is_discarded() {
        let root = directory("corrupt");
        let store = Store::open(&root).expect("the store opens");
        store.save_hollow(41, 2, 3, 99, 64, &[0xff]);
        let path = root
            .join(format!("{:016x}-{:02x}", 41u64, 2u32))
            .join("00000003.hollow");
        let mut bytes = std::fs::read(&path).expect("the saved grid is read back");
        bytes[HOLLOW_HEADER] ^= 0xff;
        std::fs::write(&path, &bytes).expect("the corrupted grid is written");
        assert_eq!(
            store.load_hollow(41, 2, 3, 99, 1),
            None,
            "a grid whose bytes no longer match their crc is discarded"
        );
    }
}
