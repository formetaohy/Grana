use std::path::{Path, PathBuf};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::Timing;
use crate::encoder::{Encoder, Sample};
use crate::error::Error;
use crate::format::Format;
use crate::movie::{Codec, Movie};
use crate::recovery::Recovery;

const MANIFEST: &str = "manifest.toml";

const VERSION: u32 = 1;

const CHUNK_CAP: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    size: [u32; 2],
    fps: u32,
    transparent: bool,
    frames: u32,
    fingerprint: String,
    complete: bool,
    #[serde(default, rename = "frame")]
    records: Vec<FrameRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FrameRecord {
    index: u32,
    time: u32,
    file: String,
    bytes: u64,
    sha256: String,
}

pub struct MovieStart {
    pub frames: MovieFrames,
    pub start: u32,
    pub resumed: u32,
}

pub struct MovieFrames {
    path: PathBuf,
    directory: PathBuf,
    size: [u32; 2],
    fps: u32,
    transparent: bool,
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

fn frame_name(index: u32) -> String {
    format!("frame-{index:04}.png")
}

pub(crate) fn checkpoint_directory(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "movie".to_string());
    path.with_file_name(format!(".{name}.frames"))
}

fn fresh(
    path: &Path,
    directory: PathBuf,
    size: [u32; 2],
    fps: u32,
    transparent: bool,
    frames: u32,
    fingerprint: &str,
) -> Result<MovieFrames, Error> {
    if directory.exists() {
        std::fs::remove_dir_all(&directory).map_err(|error| Error::Write {
            path: directory.clone(),
            detail: error.to_string(),
        })?;
    }
    std::fs::create_dir_all(&directory).map_err(|error| Error::Write {
        path: directory.clone(),
        detail: error.to_string(),
    })?;
    let held = MovieFrames {
        path: path.to_path_buf(),
        directory,
        size,
        fps,
        transparent,
        frames,
        fingerprint: fingerprint.to_string(),
        next: 0,
        records: Vec::new(),
    };
    write_manifest(&held.directory, &manifest(&held, false))?;
    Ok(held)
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

fn manifest(frames: &MovieFrames, complete: bool) -> Manifest {
    Manifest {
        version: VERSION,
        size: frames.size,
        fps: frames.fps,
        transparent: frames.transparent,
        frames: frames.frames,
        fingerprint: frames.fingerprint.clone(),
        complete,
        records: frames.records.clone(),
    }
}

fn valid_record(directory: &Path, record: &FrameRecord, index: u32) -> bool {
    if record.index != index || record.file != frame_name(index) {
        return false;
    }
    let path = directory.join(&record.file);
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.len() == record.bytes => grana_file::sha256(&path)
            .map(|digest| hex(&digest) == record.sha256)
            .unwrap_or(false),
        _ => false,
    }
}

fn decode_png(path: &Path, size: [u32; 2]) -> Result<Vec<u8>, Error> {
    let file = std::fs::File::open(path).map_err(|error| Error::Write {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|error| Error::Encode(error.to_string()))?;
    let mut buffer = vec![
        0;
        reader.output_buffer_size().ok_or_else(|| Error::Encode(
            "a checkpoint frame has no output buffer".to_string()
        ))?
    ];
    let info = reader
        .next_frame(&mut buffer)
        .map_err(|error| Error::Encode(error.to_string()))?;
    if info.width != size[0] || info.height != size[1] || info.color_type != png::ColorType::Rgba {
        return Err(Error::Encode(format!(
            "the checkpoint frame {} does not match the movie size",
            path.display()
        )));
    }
    buffer.truncate(info.buffer_size());
    Ok(buffer)
}

pub fn encode_rgba_png(size: [u32; 2], rgba: &[u8]) -> Result<Vec<u8>, Error> {
    if rgba.len() != (u64::from(size[0]) * u64::from(size[1]) * 4) as usize {
        return Err(Error::Encode(
            "a movie frame does not cover its size".to_string(),
        ));
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, size[0], size[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        grana_raster::configure_png(&mut encoder);
        let mut writer = encoder
            .write_header()
            .map_err(|error| Error::Encode(error.to_string()))?;
        writer
            .write_image_data(rgba)
            .map_err(|error| Error::Encode(error.to_string()))?;
        writer
            .finish()
            .map_err(|error| Error::Encode(error.to_string()))?;
    }
    Ok(bytes)
}

impl MovieFrames {
    pub fn start(
        path: &Path,
        size: [u32; 2],
        fps: u32,
        transparent: bool,
        frames: u32,
        fingerprint: &str,
        resume: bool,
    ) -> Result<MovieStart, Error> {
        assert!(frames > 0, "a movie holds at least one frame");
        let directory = checkpoint_directory(path);
        if !resume {
            let held = fresh(path, directory, size, fps, transparent, frames, fingerprint)?;
            return Ok(MovieStart {
                frames: held,
                start: 0,
                resumed: 0,
            });
        }
        if directory.exists() && !directory.is_dir() {
            return Err(Error::Checkpoint {
                path: directory,
                detail: "the checkpoint target is not a folder".to_string(),
            });
        }
        let manifest_path = directory.join(MANIFEST);
        if !manifest_path.is_file() {
            let held = fresh(path, directory, size, fps, transparent, frames, fingerprint)?;
            return Ok(MovieStart {
                frames: held,
                start: 0,
                resumed: 0,
            });
        }
        let held = match read_manifest(&manifest_path) {
            Ok(held)
                if held.version == VERSION
                    && held.size == size
                    && held.fps == fps
                    && held.transparent == transparent
                    && held.frames == frames
                    && held.fingerprint == fingerprint
                    && !(held.complete && held.records.len() != frames as usize) =>
            {
                held
            }
            _ => {
                let held = fresh(path, directory, size, fps, transparent, frames, fingerprint)?;
                return Ok(MovieStart {
                    frames: held,
                    start: 0,
                    resumed: 0,
                });
            }
        };
        let mut records = Vec::new();
        let mut next = 0u32;
        for record in &held.records {
            if !valid_record(&directory, record, next) {
                break;
            }
            records.push(record.clone());
            next += 1;
        }
        let keep = records
            .iter()
            .map(|record| record.file.clone())
            .collect::<std::collections::BTreeSet<_>>();
        let entries = std::fs::read_dir(&directory).map_err(|error| Error::Checkpoint {
            path: directory.clone(),
            detail: error.to_string(),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| Error::Checkpoint {
                path: directory.clone(),
                detail: error.to_string(),
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != MANIFEST && !keep.contains(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let held = MovieFrames {
            path: path.to_path_buf(),
            directory,
            size,
            fps,
            transparent,
            frames,
            fingerprint: fingerprint.to_string(),
            next,
            records,
        };
        write_manifest(&held.directory, &manifest(&held, next == frames))?;
        Ok(MovieStart {
            frames: held,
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

    pub fn push_png(&mut self, time: u32, png: &[u8]) -> Result<(), Error> {
        assert!(
            self.next < self.frames,
            "a movie holds no more frames than its count"
        );
        let file = frame_name(self.next);
        let path = self.directory.join(&file);
        std::fs::write(&path, png).map_err(|error| Error::Write {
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
        write_manifest(&self.directory, &manifest(self, self.next == self.frames))
    }

    fn verify(&self) -> Result<(), Error> {
        if self.next != self.frames || self.records.len() != self.frames as usize {
            return Err(Error::Incomplete {
                index: self.next,
                frames: self.frames,
            });
        }
        for (index, record) in self.records.iter().enumerate() {
            let index = index as u32;
            if !valid_record(&self.directory, record, index) {
                return Err(Error::Integrity {
                    path: self.directory.clone(),
                    detail: format!("frame {index} is missing or damaged"),
                });
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<(PathBuf, Timing), Error> {
        self.verify()?;
        let format = Format::of(self.transparent);
        let mut timing = Timing::default();
        match format {
            Format::Png => {
                let started = Instant::now();
                let mut movie = Movie::create(&self.path, self.size, self.fps, format)?;
                for record in &self.records {
                    let path = self.directory.join(&record.file);
                    let bytes = std::fs::read(&path).map_err(|error| Error::Write {
                        path,
                        detail: error.to_string(),
                    })?;
                    movie.sample(&bytes, true)?;
                }
                timing.encode_ms = started.elapsed().as_secs_f64() * 1.0e3;
                let started = Instant::now();
                movie.finish(Codec::Png)?;
                timing.write_ms = started.elapsed().as_secs_f64() * 1.0e3;
            }
            Format::H264 => {
                let chunk = (self.fps.saturating_mul(2) as usize).clamp(1, CHUNK_CAP);
                let indices = (0..self.records.len())
                    .collect::<Vec<_>>()
                    .chunks(chunk)
                    .map(|slice| slice.to_vec())
                    .collect::<Vec<_>>();
                let started = Instant::now();
                let encoded = indices
                    .par_iter()
                    .map(|chunk| self.encode_chunk(chunk))
                    .collect::<Result<Vec<_>, Error>>()?;
                timing.encode_ms = started.elapsed().as_secs_f64() * 1.0e3;
                timing.chunks = encoded.len();
                let Some(first) = encoded.first() else {
                    return Err(Error::Incomplete {
                        index: 0,
                        frames: self.frames,
                    });
                };
                let (sps, pps) = (&first.sps, &first.pps);
                if encoded
                    .iter()
                    .any(|held| held.sps != *sps || held.pps != *pps)
                {
                    return Err(Error::Encode(
                        "parallel movie chunks produced different parameter sets".to_string(),
                    ));
                }
                let started = Instant::now();
                let mut movie = Movie::create(&self.path, self.size, self.fps, format)?;
                for held in &encoded {
                    for sample in &held.samples {
                        movie.sample(&sample.bytes, sample.key)?;
                    }
                }
                movie.finish(Codec::H264 {
                    sps: sps.clone(),
                    pps: pps.clone(),
                })?;
                timing.write_ms = started.elapsed().as_secs_f64() * 1.0e3;
            }
        }
        if let Err(error) = std::fs::remove_dir_all(&self.directory)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(Error::Write {
                path: self.directory,
                detail: error.to_string(),
            });
        }
        Ok((self.path, timing))
    }

    fn encode_chunk(&self, indices: &[usize]) -> Result<EncodedChunk, Error> {
        let mut encoder = Encoder::new(self.size, self.fps)?;
        let mut samples = Vec::with_capacity(indices.len());
        for index in indices {
            let record = &self.records[*index];
            let path = self.directory.join(&record.file);
            let rgba = decode_png(&path, self.size)?;
            samples.push(encoder.encode(&rgba)?);
        }
        let (sps, pps) = encoder.parameter_sets()?;
        Ok(EncodedChunk {
            samples,
            sps: sps.to_vec(),
            pps: pps.to_vec(),
        })
    }
}

struct EncodedChunk {
    samples: Vec<Sample>,
    sps: Vec<u8>,
    pps: Vec<u8>,
}

pub(crate) fn diagnose(path: &Path) -> Option<Recovery> {
    let directory = checkpoint_directory(path);
    if !directory.exists() {
        return None;
    }
    let manifest_path = directory.join(MANIFEST);
    let mut total = 0u32;
    let mut saved = 0u32;
    let mut damaged = Vec::new();
    let mut stale = false;
    let mut recorded = std::collections::BTreeSet::new();
    if manifest_path.is_file() {
        match read_manifest(&manifest_path) {
            Ok(held) => {
                total = held.frames;
                if held.version != VERSION {
                    stale = true;
                }
                for record in &held.records {
                    recorded.insert(record.file.clone());
                    if valid_record(&directory, record, record.index) {
                        saved += 1;
                    } else {
                        damaged.push(record.index);
                    }
                }
                if held.complete
                    && (held.records.len() != held.frames as usize || saved != held.frames)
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
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && name != MANIFEST && !recorded.contains(&name) {
                orphans += 1;
            }
        }
    }
    Some(Recovery::new(
        "movie", directory, total, saved, damaged, orphans, stale,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(size: [u32; 2], shade: u8) -> Vec<u8> {
        let mut pixels = vec![0u8; (size[0] * size[1] * 4) as usize];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[shade, shade, shade, 255]);
        }
        pixels
    }

    #[test]
    fn movie_checkpoints_resume_and_verify() {
        let base = std::env::temp_dir().join(format!("grana-video-frames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let size = [16, 16];
        let path = base.join("movie.mp4");
        let started = MovieFrames::start(&path, size, 1, false, 3, "fp", false).unwrap();
        assert_eq!(started.start, 0);
        let mut frames = started.frames;
        frames
            .push_png(0, &encode_rgba_png(size, &rgba(size, 20)).unwrap())
            .unwrap();
        frames
            .push_png(1, &encode_rgba_png(size, &rgba(size, 40)).unwrap())
            .unwrap();
        drop(frames);
        assert!(!path.exists());
        let resumed = MovieFrames::start(&path, size, 1, false, 3, "fp", true).unwrap();
        assert_eq!(resumed.start, 2);
        assert_eq!(resumed.resumed, 2);
        let mut frames = resumed.frames;
        frames
            .push_png(2, &encode_rgba_png(size, &rgba(size, 60)).unwrap())
            .unwrap();
        let (finished, timing) = frames.finish().unwrap();
        assert_eq!(finished, path);
        assert!(path.is_file());
        assert_eq!(timing.chunks, 2);
        assert!(!checkpoint_directory(&path).exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn movie_checkpoints_detect_damage() {
        let base = std::env::temp_dir().join(format!("grana-video-damage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let size = [16, 16];
        let path = base.join("movie.mp4");
        let started = MovieFrames::start(&path, size, 10, false, 2, "fp", false).unwrap();
        let mut frames = started.frames;
        frames
            .push_png(0, &encode_rgba_png(size, &rgba(size, 20)).unwrap())
            .unwrap();
        drop(frames);
        let directory = checkpoint_directory(&path);
        std::fs::write(directory.join("frame-0000.png"), b"broken").unwrap();
        let report = diagnose(&path).unwrap();
        assert_eq!(report.saved(), 0);
        assert_eq!(report.total(), 2);
        assert_eq!(report.damaged(), &[0]);
        assert!(!report.stale());
        let resumed = MovieFrames::start(&path, size, 10, false, 2, "fp", true).unwrap();
        assert_eq!(resumed.start, 0);
        assert_eq!(resumed.resumed, 0);
        assert!(!directory.join("frame-0000.png").exists());
        drop(resumed);
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn movie_resume_cleans_orphans_and_stale_manifests() {
        let base =
            std::env::temp_dir().join(format!("grana-video-recovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let size = [16, 16];
        let path = base.join("movie.mp4");
        let started = MovieFrames::start(&path, size, 1, false, 2, "fp", false).unwrap();
        let mut frames = started.frames;
        frames
            .push_png(0, &encode_rgba_png(size, &rgba(size, 20)).unwrap())
            .unwrap();
        drop(frames);
        let directory = checkpoint_directory(&path);
        std::fs::write(directory.join("orphan.png"), b"orphan").unwrap();
        let report = diagnose(&path).unwrap();
        assert_eq!(report.saved(), 1);
        assert_eq!(report.total(), 2);
        assert_eq!(report.orphans(), 1);
        assert!(!report.stale());
        let resumed = MovieFrames::start(&path, size, 1, false, 2, "fp", true).unwrap();
        assert_eq!(resumed.start, 1);
        assert!(!directory.join("orphan.png").exists());
        drop(resumed);
        let stale = MovieFrames::start(&path, size, 1, false, 2, "other", true).unwrap();
        assert_eq!(stale.start, 0);
        assert_eq!(stale.resumed, 0);
        drop(stale);
        assert!(!directory.join("frame-0000.png").exists());
        std::fs::remove_file(directory.join("manifest.toml")).unwrap();
        std::fs::write(directory.join("frame-0000.png"), b"orphan").unwrap();
        let orphan = MovieFrames::start(&path, size, 1, false, 2, "fp", true).unwrap();
        assert_eq!(orphan.start, 0);
        assert!(!directory.join("frame-0000.png").exists());
        drop(orphan);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
