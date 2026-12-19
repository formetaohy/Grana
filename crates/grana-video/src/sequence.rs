use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::recovery::Recovery;

const MANIFEST: &str = ".grana-sequence.toml";

const VERSION: u32 = 1;

pub(crate) fn frame_name(stem: &str, index: u32, time: u32) -> String {
    format!("{stem}-{index:04}-t{time:04}.png")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    stem: String,
    frames: u32,
    fingerprint: String,
    complete: bool,
    #[serde(default, rename = "frame")]
    done: Vec<FrameRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FrameRecord {
    index: u32,
    time: u32,
    file: String,
    bytes: u64,
    sha256: String,
}

pub struct Start {
    pub sequence: Sequence,
    pub start: u32,
    pub resumed: u32,
}

pub struct Sequence {
    directory: PathBuf,
    stem: String,
    frames: u32,
    fingerprint: String,
    next: u32,
    records: Vec<FrameRecord>,
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn read_manifest(path: &Path) -> Result<Manifest, Error> {
    let text = std::fs::read_to_string(path).map_err(|error| Error::Write {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    toml::from_str(&text).map_err(|error| Error::Write {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })
}

fn write_manifest(directory: &Path, manifest: &Manifest) -> Result<(), Error> {
    let path = directory.join(MANIFEST);
    let text = toml::to_string_pretty(manifest).map_err(|error| Error::Write {
        path: path.clone(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes()).map_err(|error| Error::Write {
        path,
        detail: error.to_string(),
    })
}

fn manifest(
    stem: &str,
    frames: u32,
    fingerprint: &str,
    complete: bool,
    done: Vec<FrameRecord>,
) -> Manifest {
    Manifest {
        version: VERSION,
        stem: stem.to_string(),
        frames,
        fingerprint: fingerprint.to_string(),
        complete,
        done,
    }
}

fn valid_record(directory: &Path, record: &FrameRecord) -> bool {
    let path = directory.join(&record.file);
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.len() == record.bytes => grana_file::sha256(&path)
            .map(|digest| hex(&digest) == record.sha256)
            .unwrap_or(false),
        _ => false,
    }
}

fn frame_like(stem: &str, name: &str) -> bool {
    name.strip_prefix(stem)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|rest| {
            let mut parts = rest.split("-t");
            match (parts.next(), parts.next(), parts.next()) {
                (Some(index), Some(time), None) => {
                    !index.is_empty()
                        && !time.is_empty()
                        && index.bytes().all(|byte| byte.is_ascii_digit())
                        && time.bytes().all(|byte| byte.is_ascii_digit())
                }
                _ => false,
            }
        })
}

fn create(directory: &Path, stem: &str, frames: u32, fingerprint: &str) -> Result<Sequence, Error> {
    std::fs::create_dir_all(directory).map_err(|error| Error::Write {
        path: directory.to_path_buf(),
        detail: error.to_string(),
    })?;
    write_manifest(
        directory,
        &manifest(stem, frames, fingerprint, false, Vec::new()),
    )?;
    Ok(Sequence {
        directory: directory.to_path_buf(),
        stem: stem.to_string(),
        frames,
        fingerprint: fingerprint.to_string(),
        next: 0,
        records: Vec::new(),
    })
}

fn reset(directory: &Path, stem: &str, frames: u32, fingerprint: &str) -> Result<Sequence, Error> {
    if directory.exists() {
        std::fs::remove_dir_all(directory).map_err(|error| Error::Write {
            path: directory.to_path_buf(),
            detail: error.to_string(),
        })?;
    }
    create(directory, stem, frames, fingerprint)
}

impl Sequence {
    pub fn start(
        directory: &Path,
        stem: &str,
        frames: u32,
        fingerprint: &str,
        resume: bool,
    ) -> Result<Start, Error> {
        assert!(frames > 0, "a frame sequence holds at least one frame");
        if !resume {
            if directory.exists() {
                return Err(Error::Exists {
                    path: directory.to_path_buf(),
                });
            }
            let sequence = create(directory, stem, frames, fingerprint)?;
            return Ok(Start {
                sequence,
                start: 0,
                resumed: 0,
            });
        }
        if directory.exists() && !directory.is_dir() {
            return Err(Error::Resume {
                path: directory.to_path_buf(),
                detail: "the target is not a folder".to_string(),
            });
        }
        let manifest_path = directory.join(MANIFEST);
        if !manifest_path.is_file() {
            if directory.exists() {
                let entries = std::fs::read_dir(directory).map_err(|error| Error::Resume {
                    path: directory.to_path_buf(),
                    detail: error.to_string(),
                })?;
                let mut remaining = 0usize;
                for entry in entries {
                    let entry = entry.map_err(|error| Error::Resume {
                        path: directory.to_path_buf(),
                        detail: error.to_string(),
                    })?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if entry.path().is_file() && frame_like(stem, &name) {
                        let _ = std::fs::remove_file(entry.path());
                    } else {
                        remaining += 1;
                    }
                }
                if remaining > 0 {
                    return Err(Error::Resume {
                        path: directory.to_path_buf(),
                        detail: format!("the folder holds no {MANIFEST} manifest"),
                    });
                }
            }
            let sequence = create(directory, stem, frames, fingerprint)?;
            return Ok(Start {
                sequence,
                start: 0,
                resumed: 0,
            });
        }
        let held = match read_manifest(&manifest_path) {
            Ok(held)
                if held.version == VERSION
                    && held.stem == stem
                    && held.frames == frames
                    && held.fingerprint == fingerprint
                    && !(held.complete && held.done.len() != frames as usize) =>
            {
                held
            }
            _ => {
                let sequence = reset(directory, stem, frames, fingerprint)?;
                return Ok(Start {
                    sequence,
                    start: 0,
                    resumed: 0,
                });
            }
        };
        let mut records = Vec::new();
        let mut next = 0u32;
        for record in &held.done {
            if record.index != next || record.file != frame_name(stem, record.index, record.time) {
                let sequence = reset(directory, stem, frames, fingerprint)?;
                return Ok(Start {
                    sequence,
                    start: 0,
                    resumed: 0,
                });
            }
            if !valid_record(directory, record) {
                break;
            }
            records.push(record.clone());
            next += 1;
        }
        let keep = records
            .iter()
            .map(|record| record.file.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let entries = std::fs::read_dir(directory).map_err(|error| Error::Resume {
            path: directory.to_path_buf(),
            detail: error.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| Error::Resume {
                path: directory.to_path_buf(),
                detail: error.to_string(),
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != MANIFEST && !keep.contains(&name) && entry.path().is_file() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        write_manifest(
            directory,
            &manifest(stem, frames, fingerprint, next == frames, records.clone()),
        )?;
        Ok(Start {
            sequence: Sequence {
                directory: directory.to_path_buf(),
                stem: stem.to_string(),
                frames,
                fingerprint: fingerprint.to_string(),
                next,
                records,
            },
            start: next,
            resumed: next,
        })
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn frame(&self) -> u32 {
        self.next
    }

    pub fn complete(&self) -> bool {
        self.next >= self.frames
    }

    pub fn push(&mut self, time: u32, png: &[u8]) -> Result<(), Error> {
        assert!(
            self.next < self.frames,
            "a frame sequence holds no more than its frames"
        );
        let file = frame_name(&self.stem, self.next, time);
        let path = self.directory.join(&file);
        grana_file::write(&path, png).map_err(|error| Error::Write {
            path,
            detail: error.to_string(),
        })?;
        let digest = grana_file::sha256_bytes(png);
        self.records.push(FrameRecord {
            index: self.next,
            time,
            file,
            bytes: png.len() as u64,
            sha256: hex(&digest),
        });
        self.next += 1;
        write_manifest(
            &self.directory,
            &manifest(
                &self.stem,
                self.frames,
                &self.fingerprint,
                self.next == self.frames,
                self.records.clone(),
            ),
        )?;
        Ok(())
    }

    pub fn finish(self) -> Result<PathBuf, Error> {
        if !self.complete() {
            return Err(Error::Incomplete {
                index: self.next,
                frames: self.frames,
            });
        }
        let complete = manifest(
            &self.stem,
            self.frames,
            &self.fingerprint,
            true,
            self.records.clone(),
        );
        write_manifest(&self.directory, &complete)?;
        Ok(self.directory)
    }

    pub fn discard(self) {}
}

pub(crate) fn diagnose(directory: &Path) -> Option<Recovery> {
    if !directory.exists() {
        return None;
    }
    let manifest_path = directory.join(MANIFEST);
    let mut total = 0u32;
    let mut saved = 0u32;
    let mut damaged = Vec::new();
    let mut stale = false;
    let mut recorded = std::collections::BTreeSet::new();
    if !directory.is_dir() {
        return Some(Recovery::new(
            "sequence",
            directory.to_path_buf(),
            0,
            0,
            Vec::new(),
            0,
            true,
        ));
    }
    if manifest_path.is_file() {
        match read_manifest(&manifest_path) {
            Ok(held) => {
                total = held.frames;
                if held.version != VERSION {
                    stale = true;
                }
                for record in &held.done {
                    recorded.insert(record.file.clone());
                    if valid_record(directory, record) {
                        saved += 1;
                    } else {
                        damaged.push(record.index);
                    }
                }
                if held.complete
                    && (held.done.len() != held.frames as usize || saved != held.frames)
                {
                    stale = true;
                }
            }
            Err(_) => stale = true,
        }
    } else {
        stale = true;
    }
    let mut orphans = 0usize;
    if let Ok(entries) = std::fs::read_dir(directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && name != MANIFEST && !recorded.contains(&name) {
                orphans += 1;
            }
        }
    }
    Some(Recovery::new(
        "sequence",
        directory.to_path_buf(),
        total,
        saved,
        damaged,
        orphans,
        stale,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode_rgba_png;

    fn rgba(size: [u32; 2], shade: u8) -> Vec<u8> {
        let mut pixels = vec![0u8; (size[0] * size[1] * 4) as usize];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[shade, shade, shade, 255]);
        }
        pixels
    }

    #[test]
    fn sequence_recovery_cleans_orphans_and_stale_manifests() {
        let base =
            std::env::temp_dir().join(format!("grana-video-sequence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let size = [16, 16];
        let directory = base.join("frames");
        let started = Sequence::start(&directory, "tcyx", 2, "fp", false).unwrap();
        let mut sequence = started.sequence;
        sequence
            .push(0, &encode_rgba_png(size, &rgba(size, 20)).unwrap())
            .unwrap();
        drop(sequence);
        std::fs::write(directory.join("tcyx-0009-t0009.png"), b"orphan").unwrap();
        let report = diagnose(&directory).unwrap();
        assert_eq!(report.saved(), 1);
        assert_eq!(report.total(), 2);
        assert_eq!(report.orphans(), 1);
        assert!(!report.stale());
        let resumed = Sequence::start(&directory, "tcyx", 2, "fp", true).unwrap();
        assert_eq!(resumed.start, 1);
        assert!(!directory.join("tcyx-0009-t0009.png").exists());
        let mut sequence = resumed.sequence;
        sequence
            .push(1, &encode_rgba_png(size, &rgba(size, 40)).unwrap())
            .unwrap();
        assert_eq!(sequence.finish().unwrap(), directory);
        let report = diagnose(&directory).unwrap();
        assert_eq!(report.saved(), 2);
        assert!(!report.stale());

        let other = base.join("other");
        let started = Sequence::start(&other, "tcyx", 2, "old", false).unwrap();
        let mut sequence = started.sequence;
        sequence
            .push(0, &encode_rgba_png(size, &rgba(size, 20)).unwrap())
            .unwrap();
        drop(sequence);
        let reset = Sequence::start(&other, "tcyx", 2, "new", true).unwrap();
        assert_eq!(reset.start, 0);
        assert_eq!(reset.resumed, 0);
        assert!(!other.join("tcyx-0000-t0000.png").exists());
        drop(reset);

        let orphan = base.join("orphan");
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(orphan.join("tcyx-0000-t0000.png"), b"orphan").unwrap();
        let started = Sequence::start(&orphan, "tcyx", 2, "fp", true).unwrap();
        assert_eq!(started.start, 0);
        assert!(!orphan.join("tcyx-0000-t0000.png").exists());
        drop(started);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
