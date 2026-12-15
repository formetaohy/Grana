use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use grana_sync::Cancel;

use crate::Error;

const EOCD: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const LOCATOR: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const ZIP64: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const EOCD_SIZE: u64 = 22;
const LOCATOR_SIZE: u64 = 20;
const ZIP64_PREFIX: u64 = 56;
const SCAN: u64 = EOCD_SIZE + 65_535;

pub(crate) fn normalize(path: &Path, cancel: &Cancel, digest: &str) -> Result<String, Error> {
    let truncated = strip(path)?;
    match truncated {
        None => Ok(digest.to_string()),
        Some(()) => crate::integrity::digest(path, cancel),
    }
}

fn storage(path: &Path, detail: String) -> Error {
    Error::storage(format!("`{}`: {detail}", path.display()))
}

fn strip(path: &Path) -> Result<Option<()>, Error> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| storage(path, error.to_string()))?;
    let length = file
        .metadata()
        .map_err(|error| storage(path, error.to_string()))?
        .len();
    let Some(tail) =
        rewrite(&mut file, length).map_err(|error| storage(path, error.to_string()))?
    else {
        return Ok(None);
    };
    let (cut, eocd) = tail;
    file.set_len(cut)
        .map_err(|error| storage(path, error.to_string()))?;
    file.seek(SeekFrom::Start(cut))
        .map_err(|error| storage(path, error.to_string()))?;
    file.write_all(&eocd)
        .map_err(|error| storage(path, error.to_string()))?;
    file.flush()
        .map_err(|error| storage(path, error.to_string()))?;
    Ok(Some(()))
}

fn rewrite(file: &mut File, length: u64) -> std::io::Result<Option<(u64, Vec<u8>)>> {
    if length < EOCD_SIZE + LOCATOR_SIZE + ZIP64_PREFIX + 12 {
        return Ok(None);
    }
    let scan = SCAN.min(length);
    let start = length - scan;
    let mut tail = vec![0u8; scan as usize];
    file.seek(SeekFrom::Start(start))?;
    file.read_exact(&mut tail)?;
    let Some(eocd_at) = locate(&tail) else {
        return Ok(None);
    };
    let eocd = &tail[eocd_at..];
    if eocd_at < LOCATOR_SIZE as usize {
        return Ok(None);
    }
    let locator = &tail[eocd_at - LOCATOR_SIZE as usize..eocd_at];
    if locator[0..4] != LOCATOR {
        return Ok(None);
    }
    let offset64 = u64::from_le_bytes(locator[8..16].try_into().expect("a locator offset"));
    let Some(zip64_end) = offset64.checked_add(ZIP64_PREFIX) else {
        return Ok(None);
    };
    if zip64_end > length || offset64 >= start + eocd_at as u64 - LOCATOR_SIZE {
        return Ok(None);
    }
    let mut head = [0u8; ZIP64_PREFIX as usize];
    file.seek(SeekFrom::Start(offset64))?;
    file.read_exact(&mut head)?;
    if head[0..4] != ZIP64 {
        return Ok(None);
    }
    let size64 = u64::from_le_bytes(head[4..12].try_into().expect("a zip64 record size"));
    let entries64 = u64::from_le_bytes(head[32..40].try_into().expect("a zip64 entry count"));
    let directory64 = u64::from_le_bytes(head[40..48].try_into().expect("a zip64 directory size"));
    let offset64_directory =
        u64::from_le_bytes(head[48..56].try_into().expect("a zip64 directory offset"));
    let Some(follows) = offset64
        .checked_add(12)
        .and_then(|at| at.checked_add(size64))
    else {
        return Ok(None);
    };
    let Some(locator_end) = follows.checked_add(LOCATOR_SIZE) else {
        return Ok(None);
    };
    if locator_end != start + eocd_at as u64 {
        return Ok(None);
    }
    let entries = u16::from_le_bytes([eocd[10], eocd[11]]);
    let directory = u32::from_le_bytes([eocd[12], eocd[13], eocd[14], eocd[15]]);
    if entries64 != u64::from(entries)
        || directory64 != u64::from(directory)
        || offset64_directory
            != u64::from(u32::from_le_bytes([eocd[16], eocd[17], eocd[18], eocd[19]]))
    {
        return Ok(None);
    }
    Ok(Some((offset64, eocd.to_vec())))
}

fn locate(tail: &[u8]) -> Option<usize> {
    let mut at = tail.len();
    while at >= 4 {
        let found = tail[..at].windows(4).rposition(|window| window == EOCD)?;
        let end = found.checked_add(EOCD_SIZE as usize)?;
        if end > tail.len() {
            return None;
        }
        let comment = u16::from_le_bytes([tail[end - 2], tail[end - 1]]) as usize;
        if end.checked_add(comment) == Some(tail.len()) {
            return Some(found);
        }
        at = found;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use super::*;

    fn fixture(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "grana-weight-archive-{name}-{}",
            std::process::id()
        ));
        let mut file = File::create(&path).expect("the fixture is created");
        file.write_all(bytes).expect("the fixture bytes write");
        path
    }

    fn eocd(entries: u16, directory_size: u32, directory_offset: u32) -> Vec<u8> {
        let mut bytes = EOCD.to_vec();
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&directory_offset.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    }

    fn locator(offset64: u64) -> Vec<u8> {
        let mut bytes = LOCATOR.to_vec();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&offset64.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes
    }

    fn zip64(entries: u64, directory_size: u64, directory_offset: u64) -> Vec<u8> {
        let mut bytes = ZIP64.to_vec();
        bytes.extend_from_slice(&44u64.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&directory_offset.to_le_bytes());
        bytes
    }

    fn archive() -> Vec<u8> {
        let mut bytes = b"payload-bytes".to_vec();
        let offset64 = bytes.len() as u64;
        bytes.extend(zip64(3, 30, 13));
        bytes.extend(locator(offset64));
        bytes.extend(eocd(3, 30, 13));
        bytes
    }

    #[test]
    fn a_zip64_end_record_is_stripped_when_the_plain_record_agrees() {
        let path = fixture("strip", &archive());
        let cancel = Cancel::new();
        let digest = normalize(&path, &cancel, "pinned").expect("the archive normalizes");
        let stored = std::fs::read(&path).expect("the normalized archive reads");
        let mut wanted = b"payload-bytes".to_vec();
        wanted.extend(eocd(3, 30, 13));
        assert_eq!(stored, wanted);
        assert_eq!(
            digest,
            crate::integrity::digest(&path, &Cancel::new()).expect("the digest recomputes")
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_archive_without_a_zip64_tail_is_left_untouched() {
        let mut bytes = b"payload-bytes".to_vec();
        bytes.extend(eocd(3, 30, 13));
        let path = fixture("plain", &bytes);
        let cancel = Cancel::new();
        let digest = normalize(&path, &cancel, "pinned").expect("the archive normalizes");
        assert_eq!(digest, "pinned");
        assert_eq!(std::fs::read(&path).expect("the archive reads"), bytes);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_saturated_plain_record_keeps_its_zip64_tail() {
        let mut bytes = b"payload-bytes".to_vec();
        let offset64 = bytes.len() as u64;
        bytes.extend(zip64(3, 30, 13));
        bytes.extend(locator(offset64));
        bytes.extend(eocd(u16::MAX, u32::MAX, u32::MAX));
        let path = fixture("saturated", &bytes);
        let cancel = Cancel::new();
        let digest = normalize(&path, &cancel, "pinned").expect("the archive normalizes");
        assert_eq!(digest, "pinned");
        assert_eq!(std::fs::read(&path).expect("the archive reads"), bytes);
        let _ = std::fs::remove_file(&path);
    }
}
