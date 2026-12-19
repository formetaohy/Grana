use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Error;

const MANIFEST: &str = ".grana-sequence.toml";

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

enum Mode {
    Atomic(grana_file::Atomic),
    Resume,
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
    mode: Mode,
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
        version: 1,
        stem: stem.to_string(),
        frames,
        fingerprint: fingerprint.to_string(),
        complete,
        done,
    }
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
            let atomic =
                grana_file::Atomic::directory(directory).map_err(|error| Error::Write {
                    path: directory.to_path_buf(),
                    detail: error.to_string(),
                })?;
            return Ok(Start {
                sequence: Sequence {
                    directory: directory.to_path_buf(),
                    stem: stem.to_string(),
                    frames,
                    fingerprint: fingerprint.to_string(),
                    mode: Mode::Atomic(atomic),
                    next: 0,
                    records: Vec::new(),
                },
                start: 0,
                resumed: 0,
            });
        }
        let manifest_path = directory.join(MANIFEST);
        let mut records = Vec::new();
        let mut next = 0u32;
        if directory.exists() {
            if !directory.is_dir() {
                return Err(Error::Resume {
                    path: directory.to_path_buf(),
                    detail: "the target is not a folder".to_string(),
                });
            }
            if manifest_path.is_file() {
                let held = read_manifest(&manifest_path)?;
                if held.version != 1 {
                    return Err(Error::Resume {
                        path: directory.to_path_buf(),
                        detail: format!("manifest version {} is not supported", held.version),
                    });
                }
                if held.stem != stem || held.frames != frames || held.fingerprint != fingerprint {
                    return Err(Error::Resume {
                        path: directory.to_path_buf(),
                        detail: "the existing frames were rendered with different settings"
                            .to_string(),
                    });
                }
                for record in &held.done {
                    if record.index != next
                        || record.file != frame_name(stem, record.index, record.time)
                    {
                        return Err(Error::Resume {
                            path: directory.to_path_buf(),
                            detail: "manifest frame entries are not in order".to_string(),
                        });
                    }
                    let path = directory.join(&record.file);
                    let valid = match std::fs::metadata(&path) {
                        Ok(metadata) if metadata.len() == record.bytes => grana_file::sha256(&path)
                            .map(|digest| hex(&digest) == record.sha256)
                            .unwrap_or(false),
                        _ => false,
                    };
                    if !valid {
                        break;
                    }
                    records.push(record.clone());
                    next += 1;
                }
                for record in held.done.iter().skip(records.len()) {
                    if record.file == frame_name(stem, record.index, record.time) {
                        let _ = std::fs::remove_file(directory.join(&record.file));
                    }
                }
            } else if std::fs::read_dir(directory)
                .map_err(|error| Error::Resume {
                    path: directory.to_path_buf(),
                    detail: error.to_string(),
                })?
                .next()
                .is_some()
            {
                return Err(Error::Resume {
                    path: directory.to_path_buf(),
                    detail: format!("the folder holds no {MANIFEST} manifest"),
                });
            }
        } else {
            std::fs::create_dir_all(directory).map_err(|error| Error::Write {
                path: directory.to_path_buf(),
                detail: error.to_string(),
            })?;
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
                mode: Mode::Resume,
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
        let base = match &self.mode {
            Mode::Atomic(atomic) => atomic.staging().to_path_buf(),
            Mode::Resume => self.directory.clone(),
        };
        let file = frame_name(&self.stem, self.next, time);
        let path = base.join(&file);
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
        if matches!(self.mode, Mode::Resume) {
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
        }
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
        let directory = self.directory.clone();
        match self.mode {
            Mode::Atomic(atomic) => {
                write_manifest(atomic.staging(), &complete)?;
                atomic.commit().map_err(|error| Error::Write {
                    path: directory.clone(),
                    detail: error.to_string(),
                })?;
            }
            Mode::Resume => write_manifest(&directory, &complete)?,
        }
        Ok(directory)
    }

    pub fn discard(self) {
        match self.mode {
            Mode::Atomic(atomic) => drop(atomic),
            Mode::Resume => {}
        }
    }
}
