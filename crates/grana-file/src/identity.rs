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
            modified: stamp_or_zero(metadata.modified()),
            created: stamp_or_zero(metadata.created()),
            file: file_stamp(path, metadata).unwrap_or(0),
        }
    }

    pub fn held(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        let modified = stamp(metadata.modified())?;
        let created = stamp(metadata.created())?;
        let file = file_stamp(path, &metadata)?;
        Some(Self {
            length: metadata.len(),
            modified,
            created,
            file,
        })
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
    stamp_or_zero(metadata.modified())
}

pub fn created(metadata: &Metadata) -> u128 {
    stamp_or_zero(metadata.created())
}

fn nanos(time: SystemTime) -> Option<u128> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos())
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

fn stamp(at: std::io::Result<SystemTime>) -> Option<u128> {
    at.ok().and_then(nanos)
}

fn stamp_or_zero(at: std::io::Result<SystemTime>) -> u128 {
    stamp(at).unwrap_or(0)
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
fn file_stamp(path: &Path, _metadata: &Metadata) -> Option<u64> {
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let Ok(file) = std::fs::File::open(path) else {
        return None;
    };
    let mut information = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    let success =
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), information.as_mut_ptr()) };
    if success == 0 {
        return None;
    }
    let information = unsafe { information.assume_init() };
    let index =
        (u64::from(information.nFileIndexHigh) << 32) | u64::from(information.nFileIndexLow);
    Some(mix(index, u64::from(information.dwVolumeSerialNumber)))
}

#[cfg(unix)]
fn file_stamp(_path: &Path, metadata: &Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    Some(mix(metadata.ino(), metadata.dev()))
}

#[cfg(not(any(windows, unix)))]
fn file_stamp(_path: &Path, _metadata: &Metadata) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_directory(name: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!("grana-file-identity-{name}"));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the fixture directory is created");
        directory
    }

    #[test]
    fn sibling_files_of_identical_content_have_distinct_stamps() {
        let directory = fixture_directory("siblings");
        let first = directory.join("first.bin");
        let second = directory.join("second.bin");
        let content = vec![7u8; 128];
        std::fs::write(&first, &content).expect("the first fixture is written");
        std::fs::write(&second, &content).expect("the second fixture is written");
        let first_metadata = std::fs::metadata(&first).expect("the first fixture stats");
        let second_metadata = std::fs::metadata(&second).expect("the second fixture stats");
        let first_stamp = file_stamp(&first, &first_metadata).expect("the file index is read");
        let second_stamp = file_stamp(&second, &second_metadata).expect("the file index is read");
        assert_ne!(
            first_stamp, second_stamp,
            "two distinct files share no file index"
        );
        assert_eq!(
            file_stamp(&first, &first_metadata),
            Some(first_stamp),
            "the file index of one file is stable"
        );
    }

    #[test]
    fn identities_of_distinct_sibling_files_differ() {
        let directory = fixture_directory("identity");
        let first = directory.join("alpha.bin");
        let second = directory.join("beta.bin");
        std::fs::write(&first, b"same").expect("the first fixture is written");
        std::fs::write(&second, b"same").expect("the second fixture is written");
        let first_metadata = std::fs::metadata(&first).expect("the first fixture stats");
        let second_metadata = std::fs::metadata(&second).expect("the second fixture stats");
        assert_ne!(
            identity(&first, &first_metadata),
            identity(&second, &second_metadata),
            "the identity mixes the canonical path and the file index"
        );
    }
}
