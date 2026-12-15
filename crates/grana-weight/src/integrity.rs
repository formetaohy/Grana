use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use grana_sync::{Cancel, Mutex};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::model::Asset;

const BUFFER: usize = 1 << 20;

struct Held {
    stamp: grana_file::Stamp,
    digest: String,
}

fn verified() -> &'static Mutex<HashMap<PathBuf, Held>> {
    static VERIFIED: OnceLock<Mutex<HashMap<PathBuf, Held>>> = OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sidecar(path: &Path) -> PathBuf {
    path.with_extension("sha256")
}

pub(crate) fn checked(asset: &Asset, path: &Path, cancel: &Cancel) -> Result<bool, Error> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(Error::storage(format!("`{}`: {error}", path.display())));
        }
    };
    let length = metadata.len();
    if length != asset.length {
        return stored(path, &metadata, cancel);
    }
    let recorded = recorded(path)?;
    if recorded.as_deref() == Some(asset.checksum)
        && verified()
            .lock_or_reset(|held| held.clear())
            .get(path)
            .is_some_and(|held| {
                held.stamp == grana_file::Stamp::of(path, &metadata)
                    && held.digest == asset.checksum
            })
    {
        return Ok(true);
    }
    let digest = digest(path, cancel)?;
    if digest != asset.checksum {
        return Ok(false);
    }
    let digest = crate::archive::normalize(path, &digest)?;
    record_digest(path, &digest)?;
    Ok(true)
}

fn stored(path: &Path, metadata: &std::fs::Metadata, cancel: &Cancel) -> Result<bool, Error> {
    let Some(recorded) = recorded(path)? else {
        return Ok(false);
    };
    if verified()
        .lock_or_reset(|held| held.clear())
        .get(path)
        .is_some_and(|held| {
            held.stamp == grana_file::Stamp::of(path, metadata) && held.digest == recorded
        })
    {
        return Ok(true);
    }
    let digest = digest(path, cancel)?;
    if digest != recorded {
        return Ok(false);
    }
    if let Some(held) = stamp(path) {
        remember(path, &digest, held);
    }
    Ok(true)
}

pub(crate) fn record_digest(path: &Path, digest: &str) -> Result<(), Error> {
    let before = stamp(path);
    let sidecar = sidecar(path);
    fs::write(&sidecar, digest)
        .map_err(|error| Error::storage(format!("`{}`: {error}", sidecar.display())))?;
    if let Some(held) = before
        && stamp(path) == Some(held)
    {
        remember(path, digest, held);
    }
    Ok(())
}

fn stamp(path: &Path) -> Option<grana_file::Stamp> {
    grana_file::Stamp::held(path)
}

fn remember(path: &Path, digest: &str, stamp: grana_file::Stamp) {
    verified().lock_or_reset(|held| held.clear()).insert(
        path.to_path_buf(),
        Held {
            stamp,
            digest: digest.to_string(),
        },
    );
}

fn recorded(path: &Path) -> Result<Option<String>, Error> {
    match fs::read_to_string(sidecar(path)) {
        Ok(text) => Ok(Some(text.trim().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::storage(format!(
            "`{}`: {error}",
            sidecar(path).display()
        ))),
    }
}

pub(crate) fn digest(path: &Path, cancel: &Cancel) -> Result<String, Error> {
    let mut file = File::open(path)
        .map_err(|error| Error::storage(format!("`{}`: {error}", path.display())))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; BUFFER];
    loop {
        if cancel.cancelled() {
            return Err(Error::Cancelled);
        }
        let read = file
            .read(&mut buffer)
            .map_err(|error| Error::storage(format!("`{}`: {error}", path.display())))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize().into()))
}

pub(crate) fn hex(digest: &[u8; 32]) -> String {
    let mut text = String::with_capacity(64);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use super::*;

    fn fixture(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "grana-weight-integrity-{name}-{}",
            std::process::id()
        ));
        let mut file = File::create(&path).expect("the fixture is created");
        file.write_all(bytes).expect("the fixture bytes write");
        path
    }

    fn asset(length: u64) -> Asset {
        Asset {
            url: "",
            length,
            checksum: "pinned-elsewhere",
        }
    }

    #[test]
    fn a_normalized_file_is_accepted_against_its_recorded_digest() {
        let path = fixture("stored.bin", b"normalized weights");
        let digest = digest(&path, &Cancel::new()).expect("the fixture digest computes");
        record_digest(&path, &digest).expect("the fixture digest records");
        assert!(
            checked(&asset(u64::MAX), &path, &Cancel::new()).expect("the stored file checks"),
            "a normalized file whose digest matches its record is accepted"
        );
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(sidecar(&path));
    }

    #[test]
    fn a_tampered_normalized_file_is_refused() {
        let path = fixture("tampered.bin", b"normalized weights");
        let digest = digest(&path, &Cancel::new()).expect("the fixture digest computes");
        record_digest(&path, &digest).expect("the fixture digest records");
        let mut file = File::create(&path).expect("the fixture is rewritten");
        file.write_all(b"forged weights, longer")
            .expect("the forged bytes write");
        drop(file);
        assert!(
            !checked(&asset(u64::MAX), &path, &Cancel::new()).expect("the stored file checks"),
            "a normalized file past its recorded digest is refused"
        );
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(sidecar(&path));
    }

    #[test]
    fn a_normalized_file_without_a_record_is_refused() {
        let path = fixture("unrecorded.bin", b"normalized weights");
        let _ = fs::remove_file(sidecar(&path));
        assert!(
            !checked(&asset(u64::MAX), &path, &Cancel::new()).expect("the stored file checks"),
            "a normalized file with no recorded digest is refused"
        );
        let _ = fs::remove_file(&path);
    }
}
