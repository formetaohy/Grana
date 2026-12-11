use std::fs::Metadata;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const START: u64 = 0xcbf2_9ce4_8422_2325;

const PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stamp {
    length: u64,
    modified: u128,
    created: u128,
    file: u64,
}

impl Stamp {
    pub fn of(path: &Path, metadata: &Metadata) -> Self {
        Self {
            length: metadata.len(),
            modified: modified(metadata),
            created: created(metadata),
            file: file_stamp(path, metadata),
        }
    }

    pub fn held(path: &Path) -> Option<Self> {
        std::fs::metadata(path)
            .ok()
            .map(|metadata| Self::of(path, &metadata))
    }
}

pub fn identity(path: &Path, metadata: &Metadata) -> u64 {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let stamp = Stamp::of(path, metadata);
    let mut hash = mix_bytes(START, resolved.to_string_lossy().as_bytes());
    hash = mix_bytes(hash, &[0xff]);
    hash = mix(hash, stamp.length);
    hash = mix128(hash, stamp.modified);
    hash = mix128(hash, stamp.created);
    mix(hash, stamp.file)
}

pub fn modified(metadata: &Metadata) -> u128 {
    stamp(metadata.modified())
}

pub fn created(metadata: &Metadata) -> u128 {
    stamp(metadata.created())
}

fn nanos(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos())
}

pub fn age(metadata: &Metadata) -> Option<Duration> {
    metadata.modified().ok()?.elapsed().ok()
}

pub fn mix(mut hash: u64, value: u64) -> u64 {
    for byte in value.to_le_bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(PRIME);
    }
    hash
}

fn stamp(at: std::io::Result<SystemTime>) -> u128 {
    at.ok().map_or(0, nanos)
}

fn mix128(hash: u64, value: u128) -> u64 {
    let hash = mix(hash, value as u64);
    mix(hash, (value >> 64) as u64)
}

fn mix_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
    }
    hash
}

#[cfg(windows)]
fn file_stamp(path: &Path, _metadata: &Metadata) -> u64 {
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *const std::ffi::c_void, information: *mut u8)
        -> i32;
    }

    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };
    let mut information = [0u8; 48];
    let success =
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), information.as_mut_ptr()) };
    if success == 0 {
        return 0;
    }
    let volume = u32::from_le_bytes(
        information[32..36]
            .try_into()
            .expect("a volume serial fits"),
    );
    let high = u32::from_le_bytes(information[36..40].try_into().expect("a file index fits"));
    let low = u32::from_le_bytes(information[40..44].try_into().expect("a file index fits"));
    let index = (u64::from(high) << 32) | u64::from(low);
    mix(index, u64::from(volume))
}

#[cfg(unix)]
fn file_stamp(_path: &Path, metadata: &Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;

    mix(metadata.ino(), metadata.dev())
}

#[cfg(not(any(windows, unix)))]
fn file_stamp(_path: &Path, _metadata: &Metadata) -> u64 {
    0
}
