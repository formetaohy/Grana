use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MANIFEST: &str = "manifest.toml";
const VERSION: u32 = 1;
const TARGET_CHUNKS: usize = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    fingerprint: String,
    frames: usize,
    #[serde(default, rename = "chunk")]
    chunks: Vec<ChunkRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FrameFile {
    pub time: u32,
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChunkRecord {
    pub index: usize,
    pub first: usize,
    pub frames: usize,
    #[serde(default, rename = "frame")]
    pub files: Vec<FrameFile>,
}

pub(crate) fn layout(frames: usize) -> Vec<(usize, usize)> {
    let count = TARGET_CHUNKS.min(frames).max(1);
    (0..count)
        .map(|index| (index * frames / count, (index + 1) * frames / count))
        .collect()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub(crate) struct Chunks {
    directory: PathBuf,
    fingerprint: String,
    frames: usize,
    layout: Vec<(usize, usize)>,
    records: Vec<Option<ChunkRecord>>,
}

impl Chunks {
    pub(crate) fn open(
        directory: PathBuf,
        fingerprint: &str,
        frames: usize,
        resume: bool,
        times: &[u32],
    ) -> Result<Self, String> {
        assert_eq!(times.len(), frames, "a chunk layout covers every frame");
        let layout = layout(frames);
        let mut held = Self {
            directory,
            fingerprint: fingerprint.to_string(),
            frames,
            layout,
            records: vec![None; layout_len(frames)],
        };
        if !resume {
            held.reset()?;
            return Ok(held);
        }
        if held.directory.exists() && !held.directory.is_dir() {
            return Err(format!(
                "the chunk checkpoint target {} is not a folder",
                held.directory.display()
            ));
        }
        let manifest_path = held.directory.join(MANIFEST);
        if !manifest_path.is_file() {
            held.reset()?;
            return Ok(held);
        }
        let manifest = match read_manifest(&manifest_path) {
            Ok(manifest)
                if manifest.version == VERSION
                    && manifest.fingerprint == fingerprint
                    && manifest.frames == frames =>
            {
                manifest
            }
            _ => {
                held.reset()?;
                return Ok(held);
            }
        };
        for record in manifest.chunks {
            let index = record.index;
            let Some((from, to)) = held.layout.get(index).copied() else {
                continue;
            };
            if record.first != from
                || record.frames != to - from
                || record.files.len() != record.frames
            {
                continue;
            }
            let valid = record.files.iter().enumerate().all(|(offset, file)| {
                file.time == times[from + offset] && valid_file(&held.chunk_dir(index), file)
            });
            if valid {
                held.records[index] = Some(record);
            }
        }
        held.clean()?;
        held.write()?;
        Ok(held)
    }

    fn reset(&mut self) -> Result<(), String> {
        if self.directory.exists() {
            std::fs::remove_dir_all(&self.directory).map_err(|error| {
                format!(
                    "failed to clear the chunk checkpoint {}: {error}",
                    self.directory.display()
                )
            })?;
        }
        std::fs::create_dir_all(&self.directory).map_err(|error| {
            format!(
                "failed to create the chunk checkpoint {}: {error}",
                self.directory.display()
            )
        })?;
        self.records = vec![None; self.layout.len()];
        self.write()
    }

    fn clean(&self) -> Result<(), String> {
        let keep = self
            .records
            .iter()
            .enumerate()
            .filter_map(|(index, record)| record.as_ref().map(|_| format!("chunk-{index}")))
            .collect::<BTreeSet<_>>();
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) => {
                return Err(format!(
                    "failed to read the chunk checkpoint {}: {error}",
                    self.directory.display()
                ));
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| {
                format!(
                    "failed to read the chunk checkpoint {}: {error}",
                    self.directory.display()
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == MANIFEST || keep.contains(&name) {
                continue;
            }
            let path = entry.path();
            let outcome = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if let Err(error) = outcome {
                return Err(format!(
                    "failed to remove the stale chunk checkpoint entry {}: {error}",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    fn write(&self) -> Result<(), String> {
        let manifest = Manifest {
            version: VERSION,
            fingerprint: self.fingerprint.clone(),
            frames: self.frames,
            chunks: self.records.iter().flatten().cloned().collect(),
        };
        let path = self.directory.join(MANIFEST);
        let text = toml::to_string_pretty(&manifest).map_err(|error| error.to_string())?;
        grana_file::write(&path, text.as_bytes()).map_err(|error| {
            format!(
                "failed to write the chunk checkpoint {}: {error}",
                path.display()
            )
        })
    }

    pub(crate) fn chunk_dir(&self, index: usize) -> PathBuf {
        self.directory.join(format!("chunk-{index}"))
    }

    pub(crate) fn completed(&self, index: usize) -> Option<&ChunkRecord> {
        self.records.get(index).and_then(Option::as_ref)
    }

    pub(crate) fn record(&mut self, record: ChunkRecord) -> Result<(), String> {
        let Some((from, to)) = self.layout.get(record.index).copied() else {
            return Err(format!(
                "the chunk {} lies outside the layout",
                record.index
            ));
        };
        if record.first != from || record.frames != to - from || record.files.len() != record.frames
        {
            return Err(format!(
                "the chunk {} does not match the layout",
                record.index
            ));
        }
        let index = record.index;
        self.records[index] = Some(record);
        self.write()
    }

    pub(crate) fn cleanup(self) -> Result<(), String> {
        match std::fs::remove_dir_all(&self.directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "failed to remove the chunk checkpoint {}: {error}",
                self.directory.display()
            )),
        }
    }
}

fn layout_len(frames: usize) -> usize {
    TARGET_CHUNKS.min(frames).max(1)
}

fn read_manifest(path: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        format!(
            "failed to read the chunk checkpoint {}: {error}",
            path.display()
        )
    })?;
    toml::from_str(&text).map_err(|error| {
        format!(
            "the chunk checkpoint {} is not valid toml: {error}",
            path.display()
        )
    })
}

fn valid_file(directory: &Path, file: &FrameFile) -> bool {
    if file.file.is_empty()
        || file.file == "."
        || file.file == ".."
        || file.file.contains('/')
        || file.file.contains('\\')
    {
        return false;
    }
    let path = directory.join(&file.file);
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == file.bytes => {
            grana_file::sha256(&path)
                .map(|digest| hex(&digest) == file.sha256)
                .unwrap_or(false)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("grana-chunk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn chunks_resume_valid_records_and_drop_damage() {
        let directory = temp("resume");
        let times = [0u32, 1, 2, 3];
        let mut chunks = Chunks::open(directory.clone(), "fp", 4, false, &times).unwrap();
        for (index, time) in times.iter().copied().enumerate().take(2) {
            let dir = chunks.chunk_dir(index);
            std::fs::create_dir_all(&dir).unwrap();
            let bytes = vec![index as u8; 8];
            std::fs::write(dir.join("frame.png"), &bytes).unwrap();
            chunks
                .record(ChunkRecord {
                    index,
                    first: index,
                    frames: 1,
                    files: vec![FrameFile {
                        time,
                        file: "frame.png".to_string(),
                        bytes: bytes.len() as u64,
                        sha256: hex(&grana_file::sha256_bytes(&bytes)),
                    }],
                })
                .unwrap();
        }
        std::fs::create_dir_all(directory.join("orphan")).unwrap();
        std::fs::write(directory.join("chunk-1").join("frame.png"), b"broken").unwrap();
        drop(chunks);
        let resumed = Chunks::open(directory.clone(), "fp", 4, true, &times).unwrap();
        assert!(resumed.completed(0).is_some());
        assert!(resumed.completed(1).is_none());
        assert!(!directory.join("orphan").exists());
        assert!(!directory.join("chunk-1").exists());
        drop(resumed);
        let stale = Chunks::open(directory.clone(), "other", 4, true, &times).unwrap();
        assert!(stale.completed(0).is_none());
        stale.cleanup().unwrap();
        assert!(!directory.exists());
    }
}
