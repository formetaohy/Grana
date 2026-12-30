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

pub(crate) fn open_time_sequence(path: &Path) -> Result<Option<(FileInfo, Box<dyn Dataset>)>> {
    let input = Input::local(path);
    if !input.fs().is_dir(path) || frames(input.fs(), path).is_none() {
        return Ok(None);
    }
    let dataset = SequenceDataset::open(&input, &SequenceReader, true)?;
    let info = dataset.info()?;
    Ok(Some((info, Box::new(dataset))))
}

const EXTENSIONS: [&str; 5] = ["tif", "tiff", "tf2", "tf8", "btf"];

pub struct SequenceReader;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Time,
    Depth,
}

struct Layout {
    files: Vec<PathBuf>,
    pure_numeric_prefix: bool,
    z_prefix: bool,
}

fn frames(fs: &Fs, dir: &Path) -> Option<Layout> {
    struct Frame {
        name: String,
        literals: Vec<String>,
        numbers: Vec<u32>,
        number: u32,
    }
    fn split(stem: &str) -> Option<(Vec<String>, Vec<u32>)> {
        let mut literals = Vec::new();
        let mut numbers = Vec::new();
        let mut literal = String::new();
        let mut digits = String::new();
        for character in stem.chars() {
            if character.is_ascii_digit() {
                if digits.len() >= 10 {
                    return None;
                }
                digits.push(character);
            } else {
                if !digits.is_empty() {
                    literals.push(std::mem::take(&mut literal));
                    numbers.push(digits.parse().ok()?);
                    digits.clear();
                }
                literal.push(character);
            }
        }
        literals.push(literal);
        if digits.is_empty() {
            return None;
        }
        literals.push(String::new());
        numbers.push(digits.parse().ok()?);
        Some((literals, numbers))
    }
    let mut found: Vec<Frame> = Vec::new();
    let mut key: Option<(Vec<String>, usize)> = None;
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
        let stem = Path::new(&name).file_stem()?.to_str()?;
        let (literals, numbers) = split(stem)?;
        match &key {
            None => key = Some((literals.clone(), numbers.len())),
            Some((held, count)) => {
                if *count != numbers.len() || *held != literals {
                    return None;
                }
            }
        }
        found.push(Frame {
            name,
            literals,
            numbers,
            number: 0,
        });
    }
    if found.len() < 2 {
        return None;
    }
    let (_, count) = key?;
    let mut varying = None;
    for index in 0..count {
        let first = found[0].numbers[index];
        if found.iter().any(|frame| frame.numbers[index] != first) {
            if varying.is_some() {
                return None;
            }
            varying = Some(index);
        }
    }
    let varying = varying?;
    for frame in &mut found {
        frame.number = frame.numbers[varying];
    }
    found.sort_by_key(|frame| frame.number);
    if found
        .windows(2)
        .any(|pair| pair[1].number == pair[0].number)
    {
        return None;
    }
    let before = &found[0].literals[varying];
    let last_token = before
        .rsplit(['_', '-'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let z_prefix =
        last_token == "z" || last_token.starts_with("slice") || last_token.starts_with("depth");
    let pure_numeric_prefix = before
        .trim_matches(|character: char| character == '_' || character == '-')
        .is_empty();
    Some(Layout {
        files: found
            .into_iter()
            .map(|frame| dir.join(frame.name))
            .collect(),
        pure_numeric_prefix,
        z_prefix,
    })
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
    axis: Axis,
    file_z: u32,
    info: FileInfo,
    geometry: ImageInfo,
    opened: Mutex<Vec<Option<Box<dyn Dataset>>>>,
}

impl SequenceDataset {
    fn open(input: &Input, reader: &SequenceReader, time_pages: bool) -> Result<Self> {
        let fs = input.fs();
        let path = input.path().to_path_buf();
        let layout = frames(fs, &path).ok_or_else(|| {
            Error::Unsupported {
                format: FORMAT_ID,
                feature: "a folder of numbered TIFF frames".into(),
                hint: Some(
                    "Name the files with one shared prefix and distinct integer counters, such as t000.tif, t001.tif or 1.tif, 2.tif.".into(),
                ),
            }
        })?;
        let frames = layout.files;
        let count = u32::try_from(frames.len()).map_err(|_| Error::Unsupported {
            format: FORMAT_ID,
            feature: "more planes than a sequence holds".into(),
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
                            "Open the multi-timepoint file itself; a sequence folder combines single-timepoint files.".into(),
                        ),
                    });
                }
                let image = image.clone();
                first = Some((dataset, info, image));
            }
        }
        let (dataset, mut info, mut image) = first.expect("a sequence holds frames");
        let axis = if time_pages
            || image.size_z > 1
            || (!layout.pure_numeric_prefix && !layout.z_prefix)
        {
            Axis::Time
        } else {
            Axis::Depth
        };
        let file_z = image.size_z;
        match axis {
            Axis::Time => {
                info.notes
                    .push(format!("{count} TIFF frames form the time axis"));
                image.size_t = count;
                image.time_increment_s = None;
            }
            Axis::Depth => {
                info.notes
                    .push(format!("{count} single-plane TIFF files form the z axis"));
                image.size_z = count;
                image.physical_size.z = None;
            }
        }
        info.path = path.display().to_string();
        info.size_bytes = size_bytes;
        info.format = reader.descriptor();
        info.format_version = None;
        image.name = Some(folder_name(&path));
        info.images = vec![image.clone()];
        info.tables.clear();
        info.spectra.clear();
        info.traces.clear();
        info.plane_count = u64::from(image.size_z)
            .saturating_mul(u64::from(image.size_c))
            .saturating_mul(u64::from(image.size_t));
        let mut opened = (0..frames.len()).map(|_| None).collect::<Vec<_>>();
        opened[0] = Some(dataset);
        Ok(Self {
            path,
            frames,
            axis,
            file_z,
            info,
            geometry: image,
            opened: Mutex::new(opened),
        })
    }

    fn target(&self, index: PlaneIndex) -> (u32, PlaneIndex) {
        match self.axis {
            Axis::Time => (
                index.t,
                PlaneIndex {
                    c: index.c,
                    z: index.z,
                    t: 0,
                },
            ),
            Axis::Depth => (
                index.z,
                PlaneIndex {
                    c: index.c,
                    z: 0,
                    t: 0,
                },
            ),
        }
    }

    fn with_frame<T>(
        &self,
        slot: u32,
        read: impl FnOnce(&mut dyn Dataset) -> Result<T>,
    ) -> Result<T> {
        let index = slot as usize;
        if index >= self.frames.len() {
            return Err(Error::Usage(format!(
                "the sequence holds {} files; slot {slot} was requested",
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
                || image.size_z != self.file_z
                || image.size_c != self.geometry.size_c
                || image.pixel_type != self.geometry.pixel_type
                || image.samples_per_pixel != self.geometry.samples_per_pixel
            {
                return Err(Error::Unsupported {
                    format: FORMAT_ID,
                    feature: format!(
                        "file {} disagrees on its geometry or sample type with the first file",
                        self.frames[index].display()
                    ),
                    hint: Some("Keep every file the same size and sample type.".into()),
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
        let key = match self.axis {
            Axis::Time => "images[].size_t",
            Axis::Depth => "images[].size_z",
        };
        map.entry(key.into())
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
                details: match self.axis {
                    Axis::Time => json!({ "t": index }),
                    Axis::Depth => json!({ "z": index }),
                },
            })
            .collect())
    }

    fn read_plane(&mut self, image: u32, index: PlaneIndex) -> Result<Plane> {
        if image != 0 {
            return Err(Error::Usage(format!(
                "the sequence holds image 0; image {image} was requested"
            )));
        }
        let (slot, local) = self.target(index);
        self.with_frame(slot, |dataset| dataset.read_plane(0, local))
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
        let (slot, local) = self.target(index);
        self.with_frame(slot, |dataset| dataset.read_plane_level(0, local, level))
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
        let (slot, local) = self.target(index);
        self.with_frame(slot, |dataset| dataset.read_region(0, local, level, region))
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
        let (slot, local) = self.target(index);
        self.with_frame(slot, |dataset| {
            dataset.stored_areas(0, local, level, region)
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
                "Files named <prefix><digits> with one shared prefix and distinct integer counters form a sequence sorted by counter; gaps in the counters are kept in order without synthesizing missing frames".into(),
                "Multi-page files and prefixed single-page files combine along time; unpadded or pure-numeric single-plane slices combine along z".into(),
                "The frame interval is not recorded; a time axis uses one second per frame".into(),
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
        frames(fs, path).map(|layout| Detection {
            format_id: FORMAT_ID,
            confidence: DetectConfidence::Likely,
            note: Some(format!(
                "{} numbered TIFF files read as one sequence",
                layout.files.len()
            )),
        })
    }

    fn open(&self, path: &Path) -> Result<Box<dyn Dataset>> {
        self.open_input(&Input::local(path))
    }

    fn open_input(&self, input: &Input) -> Result<Box<dyn Dataset>> {
        SequenceDataset::open(input, self, false)
            .map(|dataset| Box::new(dataset) as Box<dyn Dataset>)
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
    fn unpadded_numeric_slices_form_one_depth_stack() {
        let root = std::env::temp_dir().join(format!(
            "grana-zstack-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        for index in 1..=12u16 {
            write_frame(&root.join(format!("{index}.tif")), index);
        }
        let mut dataset = SequenceReader.open(&root).unwrap();
        let info = dataset.info().unwrap();
        assert_eq!(info.images[0].size_z, 12);
        assert_eq!(info.images[0].size_t, 1);
        let slice = dataset
            .read_plane(0, PlaneIndex { c: 0, z: 10, t: 0 })
            .unwrap();
        let values: Vec<u16> = slice
            .data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        assert_eq!(values, vec![11u16; 16]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn concurrent_time_pages_reads_keep_every_frame() {
        let root = std::env::temp_dir().join(format!(
            "grana-time-pages-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..4u16 {
            write_frame(&root.join(format!("{index:03}.tif")), index + 1);
        }
        let image = std::sync::Arc::new(
            crate::readout::Image::open_selected(&root, 0, true, None).unwrap(),
        );
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let image = std::sync::Arc::clone(&image);
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    for round in 0..40u32 {
                        for offset in 0..4u32 {
                            let time = (offset + round) % 4;
                            let plane = image.read_region(time, 0, 0, 0..4, 0..4, 0..1).unwrap();
                            assert_eq!(plane.value(0) as u16, (time + 1) as u16);
                        }
                    }
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn numbered_frames_with_gaps_form_one_time_axis() {
        let root = std::env::temp_dir().join(format!(
            "grana-sequence-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        write_frame(&root.join("T00001C01Z001.tif"), 1);
        write_frame(&root.join("T00003C01Z001.tif"), 2);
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
