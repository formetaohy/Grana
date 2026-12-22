use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;

use crate::core::model::{
    CheckReport, DetectConfidence, FileInfo, Finding, FormatDescriptor, ImageInfo, LsEntry,
};
use crate::core::provenance::ProvenanceMap;
use crate::core::reader::{Dataset, Detection, FormatReader, PlaneIndex, has_extension};
use crate::core::region::Region;
use crate::core::source::{Fs, Input};
use crate::core::{Error, Plane, Result};

pub const FORMAT_ID: &str = "sequence";

const EXTENSIONS: [&str; 5] = ["tif", "tiff", "tf2", "tf8", "btf"];

pub struct SequenceReader;

fn frames(fs: &Fs, dir: &Path) -> Option<Vec<PathBuf>> {
    struct Frame {
        name: String,
        prefix: String,
        number: u32,
        digits: usize,
    }
    let mut found = Vec::new();
    for entry in fs.read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.file_type().ok()?.is_dir() {
            return None;
        }
        if !has_extension(Path::new(&name), &EXTENSIONS) {
            continue;
        }
        let stem = Path::new(&name).file_stem()?.to_str()?.to_string();
        let at = stem
            .bytes()
            .rposition(|byte| !byte.is_ascii_digit())
            .map_or(0, |at| at + 1);
        let prefix = &stem[..at];
        let digits = &stem[at..];
        if digits.is_empty() || digits.len() > 9 || prefix.bytes().any(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        found.push(Frame {
            name,
            prefix: prefix.to_string(),
            number: digits.parse().ok()?,
            digits: digits.len(),
        });
    }
    if found.len() < 2 {
        return None;
    }
    let prefix = found[0].prefix.clone();
    let digits = found[0].digits;
    if found
        .iter()
        .any(|frame| frame.prefix != prefix || frame.digits != digits)
    {
        return None;
    }
    found.sort_by_key(|frame| frame.number);
    let first = found[0].number;
    if first > 1
        || found
            .windows(2)
            .any(|pair| pair[1].number != pair[0].number + 1)
    {
        return None;
    }
    Some(
        found
            .into_iter()
            .map(|frame| dir.join(frame.name))
            .collect(),
    )
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("sequence")
        .to_string()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

pub struct SequenceDataset {
    path: PathBuf,
    frames: Vec<PathBuf>,
    info: FileInfo,
    geometry: ImageInfo,
    opened: Mutex<Vec<Option<Box<dyn Dataset>>>>,
}

impl SequenceDataset {
    fn open(input: &Input, reader: &SequenceReader) -> Result<Self> {
        let fs = input.fs();
        let path = input.path().to_path_buf();
        let frames = frames(fs, &path).ok_or_else(|| {
            Error::Unsupported {
                format: FORMAT_ID,
                feature: "a folder of numbered TIFF frames".into(),
                hint: Some(
                    "Name the frames with one prefix and a contiguous zero-padded counter, such as t000.tif, t001.tif.".into(),
                ),
            }
        })?;
        let count = u32::try_from(frames.len()).map_err(|_| Error::Unsupported {
            format: FORMAT_ID,
            feature: "more time points than a sequence holds".into(),
            hint: None,
        })?;
        let mut size_bytes = 0u64;
        let mut first = None;
        for (index, frame) in frames.iter().enumerate() {
            size_bytes += fs.metadata(frame).map(|meta| meta.len()).unwrap_or(0);
            if index == 0 {
                let dataset = crate::tiff::family::TiffReader.open(frame)?;
                let info = dataset.info()?;
                let image = info.images.first().ok_or_else(|| Error::Unsupported {
                    format: FORMAT_ID,
                    feature: "a frame that holds no image".into(),
                    hint: None,
                })?;
                if image.size_t > 1 {
                    return Err(Error::Unsupported {
                        format: FORMAT_ID,
                        feature: "a frame that already holds a time axis".into(),
                        hint: Some(
                            "Open the multi-page file itself; a sequence folder combines single-timepoint frames.".into(),
                        ),
                    });
                }
                let image = image.clone();
                first = Some((dataset, info, image));
            }
        }
        let (dataset, mut info, mut image) = first.expect("a sequence holds frames");
        if count > 1 {
            info.notes
                .push(format!("{count} TIFF frames form the time axis"));
        }
        info.path = path.display().to_string();
        info.size_bytes = size_bytes;
        info.format = reader.descriptor();
        info.format_version = None;
        image.name = Some(folder_name(&path));
        image.size_t = count;
        image.time_increment_s = None;
        info.images = vec![image.clone()];
        info.tables.clear();
        info.spectra.clear();
        info.traces.clear();
        info.plane_count = u64::from(image.size_z)
            .saturating_mul(u64::from(image.size_c))
            .saturating_mul(u64::from(count));
        let mut opened = (0..frames.len()).map(|_| None).collect::<Vec<_>>();
        opened[0] = Some(dataset);
        Ok(Self {
            path,
            frames,
            info,
            geometry: image,
            opened: Mutex::new(opened),
        })
    }

    fn with_frame<T>(
        &self,
        time: u32,
        read: impl FnOnce(&mut dyn Dataset) -> Result<T>,
    ) -> Result<T> {
        let index = time as usize;
        if index >= self.frames.len() {
            return Err(Error::Usage(format!(
                "the sequence holds {} frames; frame {time} was requested",
                self.frames.len()
            )));
        }
        let mut opened = lock(&self.opened);
        if opened[index].is_none() {
            let dataset = crate::tiff::family::TiffReader.open(&self.frames[index])?;
            let info = dataset.info()?;
            let image = info.images.first().ok_or_else(|| Error::Unsupported {
                format: FORMAT_ID,
                feature: "a frame that holds no image".into(),
                hint: None,
            })?;
            if image.size_t != 1
                || image.size_x != self.geometry.size_x
                || image.size_y != self.geometry.size_y
                || image.size_z != self.geometry.size_z
                || image.size_c != self.geometry.size_c
                || image.pixel_type != self.geometry.pixel_type
                || image.samples_per_pixel != self.geometry.samples_per_pixel
            {
                return Err(Error::Unsupported {
                    format: FORMAT_ID,
                    feature: format!(
                        "frame {} disagrees on its geometry or sample type with the first frame",
                        self.frames[index].display()
                    ),
                    hint: Some("Keep every frame the same size and sample type.".into()),
                });
            }
            opened[index] = Some(dataset);
        }
        read(
            opened[index]
                .as_deref_mut()
                .expect("the requested frame is open"),
        )
    }
}

impl Dataset for SequenceDataset {
    fn info(&self) -> Result<FileInfo> {
        Ok(self.info.clone())
    }

    fn vendor_metadata(&self) -> Result<serde_json::Value> {
        Ok(json!({
            "sequence": {
                "folder": self.path.display().to_string(),
                "frames": self.frames.len(),
            }
        }))
    }

    fn provenance(&self) -> ProvenanceMap {
        let mut map = ProvenanceMap::default();
        map.entry("images[].size_t".into())
            .or_insert(crate::core::provenance::Source::Inferred);
        map
    }

    fn entries(&self) -> Result<Vec<LsEntry>> {
        Ok(self
            .frames
            .iter()
            .enumerate()
            .map(|(index, path)| LsEntry {
                kind: "frame".into(),
                name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| index.to_string()),
                offset: None,
                size: std::fs::metadata(path).ok().map(|meta| meta.len()),
                image: Some(0),
                details: json!({ "t": index }),
            })
            .collect())
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        if image != 0 {
            return Err(Error::Usage(format!(
                "the sequence holds image 0; image {image} was requested"
            )));
        }
        self.with_frame(index.t, |dataset| {
            dataset.read_plane(
                0,
                PlaneIndex {
                    c: index.c,
                    z: index.z,
                    t: 0,
                },
            )
        })
    }

    fn check(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed(format!(
            "every frame: {} numbered TIFF files, each read through the TIFF family reader",
            self.frames.len()
        ));
        let mut first = true;
        for time in 0..self.frames.len() as u32 {
            let checked = self.with_frame(time, |dataset| dataset.check())?;
            if first {
                report.checks_performed.extend(checked.checks_performed);
                first = false;
            }
            for finding in checked.findings {
                let message = format!(
                    "{}: {}",
                    self.frames[time as usize]
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    finding.message
                );
                report.push(Finding {
                    severity: finding.severity,
                    code: finding.code,
                    message,
                    offset: finding.offset,
                });
            }
        }
        Ok(report)
    }

    fn check_headers(&mut self) -> Result<CheckReport> {
        let mut report = CheckReport::new(self.path.display().to_string(), FORMAT_ID);
        report.performed(format!(
            "every frame header: {} numbered TIFF files, each read through the TIFF family reader",
            self.frames.len()
        ));
        let mut first = true;
        for time in 0..self.frames.len() as u32 {
            let checked = self.with_frame(time, |dataset| dataset.check_headers())?;
            if first {
                report.checks_performed.extend(checked.checks_performed);
                first = false;
            }
            for finding in checked.findings {
                let message = format!(
                    "{}: {}",
                    self.frames[time as usize]
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    finding.message
                );
                report.push(Finding {
                    severity: finding.severity,
                    code: finding.code,
                    message,
                    offset: finding.offset,
                });
            }
        }
        Ok(report)
    }

    fn member_files(&self) -> Vec<PathBuf> {
        self.frames
            .iter()
            .filter(|path| path.as_path() != self.path)
            .cloned()
            .collect()
    }

    fn read_plane_level(&mut self, image: u32, index: PlaneIndex, level: u32) -> Result<Plane> {
        if image != 0 {
            return Err(Error::Usage(format!(
                "the sequence holds image 0; image {image} was requested"
            )));
        }
        self.with_frame(index.t, |dataset| {
            dataset.read_plane_level(
                0,
                PlaneIndex {
                    c: index.c,
                    z: index.z,
                    t: 0,
                },
                level,
            )
        })
    }

    fn read_region(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        region: Region,
    ) -> Result<Plane> {
        if image != 0 {
            return Err(Error::Usage(format!(
                "the sequence holds image 0; image {image} was requested"
            )));
        }
        self.with_frame(index.t, |dataset| {
            dataset.read_region(
                0,
                PlaneIndex {
                    c: index.c,
                    z: index.z,
                    t: 0,
                },
                level,
                region,
            )
        })
    }

    fn stored_areas(
        &mut self,
        image: u32,
        index: PlaneIndex,
        level: u32,
        region: Option<Region>,
    ) -> Result<Option<Vec<Region>>> {
        if image != 0 {
            return Err(Error::Usage(format!(
                "the sequence holds image 0; image {image} was requested"
            )));
        }
        self.with_frame(index.t, |dataset| {
            dataset.stored_areas(
                0,
                PlaneIndex {
                    c: index.c,
                    z: index.z,
                    t: 0,
                },
                level,
                region,
            )
        })
    }
}

impl FormatReader for SequenceReader {
    fn descriptor(&self) -> FormatDescriptor {
        FormatDescriptor {
            id: FORMAT_ID.into(),
            name: "Numbered TIFF frame sequence".into(),
            vendor: "open standard (TIFF 6.0)".into(),
            extensions: EXTENSIONS.iter().map(|extension| (*extension).to_string()).collect(),
            family: "microscopy".into(),
            can_read: true,
            can_write: false,
            confidence: crate::core::provenance::Confidence::Low,
            known_gaps: vec![
                "Only frames named <prefix><digits> with one shared prefix and contiguous, equal-width numbers form a sequence; other multi-file layouts are opened frame by frame".into(),
                "The frame interval is not recorded; the time axis uses one second per frame".into(),
            ],
        }
    }

    fn sniff(&self, _head: &[u8], path: &Path) -> Option<Detection> {
        if path.is_dir() && frames(&Fs::local(), path).is_some() {
            return Some(Detection {
                format_id: FORMAT_ID,
                confidence: DetectConfidence::Likely,
                note: Some("numbered TIFF frames read as one time series".into()),
            });
        }
        None
    }

    fn sniff_input(&self, _head: &[u8], input: &Input) -> Option<Detection> {
        let fs = input.fs();
        let path = input.path();
        if !fs.is_dir(path) {
            return None;
        }
        frames(fs, path).map(|frames| Detection {
            format_id: FORMAT_ID,
            confidence: DetectConfidence::Likely,
            note: Some(format!(
                "{} numbered TIFF frames read as one time series",
                frames.len()
            )),
        })
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        self.open_input(&Input::local(path))
    }

    fn open_input(&self, input: &Input) -> Result<Box<dyn Dataset>> {
        SequenceDataset::open(input, self).map(|dataset| Box::new(dataset) as Box<dyn Dataset>)
    }

    fn reads_any_source(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Block, Channel, Fill, ImageSpec};
    use crate::core::reader::FormatReader;
    use grana_base::sync::Cancel;
    use grana_core::{
        Calibration, Extent, Intensity, Level, NoData, Spacing, VoxelData, VoxelFormat,
        VoxelSemantics,
    };

    fn write_frame(path: &Path, value: u16) {
        let levels = [Level::new(
            Extent::new(4, 4, 1),
            Spacing::new(1.0, 1.0, 1.0),
        )];
        let channel = Channel {
            name: "Channel 1",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 10.0),
            window: Intensity::new(0.0, 10.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = move |block: Block| -> std::result::Result<VoxelData, String> {
            Ok(VoxelData::U16(vec![value; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        crate::tiff::write_archive(
            path,
            &mut ImageSpec {
                name: "frame",
                channels: std::slice::from_ref(&channel),
                levels: &levels,
                placement: [0.0; 3],
                frames: 1,
                interval: Some(1.0),
                sample: VoxelFormat::U16,
                calibration: Calibration::Recorded,
                orientations: [None; 3],
                fill: Fill::EveryLevel(&fill),
                cancel: &cancel,
                progress: &mut progress,
                sidecar: None,
                metadata: &[],
            },
        )
        .unwrap();
    }

    #[test]
    fn numbered_frames_form_one_time_axis() {
        let root = std::env::temp_dir().join(format!(
            "grana-sequence-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        write_frame(&root.join("t000.tif"), 1);
        write_frame(&root.join("t001.tif"), 2);
        let mut dataset = SequenceReader.open(&root).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_t, 2);
        assert_eq!(info.images[0].size_x, 4);
        let second = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 0, t: 1 })
            .unwrap();
        assert_eq!(second.data, [2u8, 0u8].repeat(16));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
