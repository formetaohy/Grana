use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use grana_base::sync::Cancel;

use crate::weight::Error;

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
        Some(()) => crate::weight::integrity::digest(path, cancel),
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
