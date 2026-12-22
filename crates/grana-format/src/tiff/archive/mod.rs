mod layout;
mod tile;

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::archive::{Fill, Filler, ImageSpec, Written};
use rayon::prelude::*;

use crate::tiff::Error;
use tile::{LevelInfo, Request, SIDE, Tile};

const ALIGN: u64 = 8;
const ZEROS: [u8; 8] = [0; 8];
const CANCELLED: &str = "the write was cancelled";
const TILE_OVERHEAD: u64 = 256;
const POINTER_BYTES: u64 = 16;
const PAGE_OVERHEAD: u64 = 4 << 10;
const METADATA_OVERHEAD: u64 = 1 << 20;
const BATCH_BYTES: usize = 32 << 20;
const BATCH_LIMIT: usize = 256;

pub fn write_archive(path: &Path, spec: &mut ImageSpec<'_>) -> Result<Written, crate::tiff::Error> {
    spec.check();
    if matches!(
        spec.sample,
        grana_core::VoxelFormat::U64 | grana_core::VoxelFormat::I64
    ) {
        return Err(crate::error::Error::write(
            crate::error::Format::Tiff,
            path,
            "an OME-TIFF cannot carry 64-bit integer samples".to_string(),
        ));
    }
    validate(path, spec)?;
    let Fill::EveryLevel(fill) = spec.fill else {
        return Err(crate::error::Error::write(
            crate::error::Format::Tiff,
            path,
            "an OME-TIFF archive stores every resolution level".to_string(),
        ));
    };
    let levels = spec
        .levels
        .iter()
        .copied()
        .map(LevelInfo::new)
        .collect::<Vec<_>>();
    let base = levels[0];
    let planes = u64::from(spec.frames) * spec.channels.len() as u64 * u64::from(base.depth());
    let per_plane = levels.iter().map(|level| level.tiles() as u64).sum::<u64>();
    let total = usize::try_from(planes * per_plane)
        .expect("an archive writes at most this platform's tiles");
    let expected = planned(planes, per_plane, levels.len(), spec.sample);
    grana_file::require(path, expected).map_err(|error| {
        crate::error::Error::write(crate::error::Format::Tiff, path, error.to_string())
    })?;
    let description = layout::description(spec);
    let atomic = grana_file::Atomic::file(path).map_err(|error| {
        crate::error::Error::write(crate::error::Format::Tiff, path, error.to_string())
    })?;
    let file = File::create(atomic.staging()).map_err(|error| {
        crate::error::Error::write(crate::error::Format::Tiff, path, error.to_string())
    })?;
    let mut sink = Sink {
        file: BufWriter::new(file),
        path: path.to_path_buf(),
        cursor: 0,
        done: 0,
        total,
        zero: None,
    };
    sink.write(&layout::header())?;
    let mut pointer: Option<u64> = None;
    for frame in 0..spec.frames {
        for channel in 0..spec.channels.len() {
            for z in 0..base.depth() {
                if spec.cancelled() {
                    return Err(crate::error::Error::write(
                        crate::error::Format::Tiff,
                        path,
                        CANCELLED.to_string(),
                    ));
                }
                let at = align(sink.cursor);
                sink.pad(at)?;
                if let Some(held) = pointer {
                    sink.patch(held, &at.to_le_bytes())?;
                }
                let first = frame == 0 && channel == 0 && z == 0;
                let sample = layout::Sample {
                    format: spec.sample,
                    color_table: spec.channels[channel].color_table,
                };
                let (block, spots) = layout::page(
                    at,
                    base.width(),
                    base.height(),
                    base.tiles(),
                    levels.len() - 1,
                    sample,
                    first.then_some(description.as_str()),
                );
                sink.write(&block)?;
                let request = Request {
                    level: 0,
                    frame,
                    channel,
                    z,
                };
                let (offsets, counts) =
                    sink.tiles(&request, base, spec.sample, fill, spec.progress)?;
                sink.patch(spots.offsets, &offsets)?;
                sink.patch(spots.counts, &counts)?;
                let mut sub_ifds = Vec::with_capacity(levels.len() - 1);
                for (index, level) in levels.iter().enumerate().skip(1) {
                    let at = align(sink.cursor);
                    sink.pad(at)?;
                    let (block, spots) =
                        layout::sub_page(at, level.width(), level.height(), level.tiles(), sample);
                    sink.write(&block)?;
                    let request = Request {
                        level: index,
                        frame,
                        channel,
                        z,
                    };
                    let (offsets, counts) =
                        sink.tiles(&request, *level, spec.sample, fill, spec.progress)?;
                    sink.patch(spots.offsets, &offsets)?;
                    sink.patch(spots.counts, &counts)?;
                    sub_ifds.push(at);
                }
                if let Some(held) = spots.sub_ifds {
                    let mut bytes = Vec::with_capacity(sub_ifds.len() * 8);
                    for at in &sub_ifds {
                        bytes.extend_from_slice(&at.to_le_bytes());
                    }
                    sink.patch(held, &bytes)?;
                }
                assert_eq!(
                    spots.sub_ifds.is_some(),
                    !sub_ifds.is_empty(),
                    "a TIFF page points at every reduced resolution level"
                );
                pointer = Some(spots.next);
            }
        }
    }
    let bytes = sink.finish()?;
    if spec.cancelled() {
        return Err(crate::error::Error::write(
            crate::error::Format::Tiff,
            path,
            CANCELLED.to_string(),
        ));
    }
    atomic.commit().map_err(|error| {
        crate::error::Error::write(crate::error::Format::Tiff, path, error.to_string())
    })?;
    Ok(Written::new(
        path.to_path_buf(),
        spec.name.to_string(),
        spec.channels.len(),
        spec.frames,
        spec.levels.len(),
        bytes,
    ))
}

fn validate(path: &Path, spec: &ImageSpec<'_>) -> Result<(), Error> {
    for (index, level) in spec.levels.iter().enumerate() {
        let basis = level.basis();
        for axis in 0..3 {
            let column = basis.column(axis);
            if !column.iter().all(|value| value.is_finite()) {
                return Err(crate::error::Error::write(
                    crate::error::Format::Tiff,
                    path,
                    format!("resolution level {index} carries a basis that is not finite"),
                ));
            }
        }
        if !level.origin().iter().all(|value| value.is_finite()) {
            return Err(crate::error::Error::write(
                crate::error::Format::Tiff,
                path,
                format!("resolution level {index} carries an origin that is not finite"),
            ));
        }
    }
    for (index, pair) in spec.levels.windows(2).enumerate() {
        let fine = pair[0].extent();
        let coarse = pair[1].extent();
        if coarse.z() != fine.z() {
            return Err(crate::error::Error::write(
                crate::error::Format::Tiff,
                path,
                format!(
                    "resolution level {} stores {} planes where level {index} stores {}, and an OME-TIFF keeps one depth for every level",
                    index + 1,
                    coarse.z(),
                    fine.z()
                ),
            ));
        }
        if coarse.x() > fine.x() || coarse.y() > fine.y() || coarse == fine {
            return Err(crate::error::Error::write(
                crate::error::Format::Tiff,
                path,
                format!(
                    "resolution level {} does not store fewer voxels than level {index}",
                    index + 1
                ),
            ));
        }
    }
    Ok(())
}

fn align(at: u64) -> u64 {
    at.div_ceil(ALIGN) * ALIGN
}

fn planned(planes: u64, per_plane: u64, levels: usize, sample: grana_core::VoxelFormat) -> u64 {
    let tile =
        u64::from(SIDE) * u64::from(SIDE) * sample.bytes() as u64 + TILE_OVERHEAD + POINTER_BYTES;
    planes * (per_plane * tile + (levels as u64 + 1) * PAGE_OVERHEAD) + METADATA_OVERHEAD
}

fn pack(values: &[u64]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 8);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn batch_tiles(sample: grana_core::VoxelFormat) -> usize {
    let raw = (SIDE as usize).pow(2) * sample.bytes();
    (BATCH_BYTES / raw).clamp(1, BATCH_LIMIT)
}

struct Sink {
    file: BufWriter<File>,
    path: PathBuf,
    cursor: u64,
    done: usize,
    total: usize,
    zero: Option<(u64, u64)>,
}

impl Sink {
    fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.file.write_all(bytes).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        self.cursor += bytes.len() as u64;
        Ok(())
    }

    fn pad(&mut self, at: u64) -> Result<(), Error> {
        assert!(at >= self.cursor, "an archive writes its pages in order");
        let gap = usize::try_from(at - self.cursor)
            .expect("an archive pads less than this platform addresses");
        if gap > 0 {
            self.write(&ZEROS[..gap])?;
        }
        Ok(())
    }

    fn patch(&mut self, at: u64, bytes: &[u8]) -> Result<(), Error> {
        let end = self.cursor;
        self.file.seek(SeekFrom::Start(at)).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        self.file.write_all(bytes).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        self.file.seek(SeekFrom::Start(end)).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        Ok(())
    }

    fn tiles(
        &mut self,
        request: &Request,
        info: LevelInfo,
        sample: grana_core::VoxelFormat,
        fill: &Filler<'_>,
        progress: &mut dyn FnMut(usize, usize),
    ) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let count = info.tiles();
        let mut offsets = Vec::with_capacity(count);
        let mut counts = Vec::with_capacity(count);
        let batch = batch_tiles(sample);
        let mut first = 0;
        while first < count {
            let last = (first + batch).min(count);
            let blocks = (first..last)
                .into_par_iter()
                .map_init(
                    || Tile::new(sample),
                    |tile, index| {
                        let row = (index / info.across() as usize) as u32;
                        let column = (index % info.across() as usize) as u32;
                        tile.encode(*request, info, column, row, sample, fill)
                    },
                )
                .collect::<Result<Vec<_>, String>>()
                .map_err(|detail| {
                    crate::error::Error::write(crate::error::Format::Tiff, &self.path, detail)
                })?;
            for bytes in blocks {
                let (offset, count) = match bytes {
                    Some(bytes) => {
                        let offset = self.cursor;
                        self.write(&bytes)?;
                        (offset, bytes.len() as u64)
                    }
                    None => match self.zero {
                        Some(held) => held,
                        None => {
                            let bytes = tile::zero(sample);
                            let offset = self.cursor;
                            self.write(&bytes)?;
                            let held = (offset, bytes.len() as u64);
                            self.zero = Some(held);
                            held
                        }
                    },
                };
                offsets.push(offset);
                counts.push(count);
                self.done += 1;
                progress(self.done, self.total);
            }
            first = last;
        }
        Ok((pack(&offsets), pack(&counts)))
    }

    fn finish(mut self) -> Result<u64, Error> {
        let end = self.file.seek(SeekFrom::End(0)).map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        assert_eq!(
            end, self.cursor,
            "the archive length matches the written layout"
        );
        let file = self.file.into_inner().map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        file.sync_all().map_err(|error| {
            crate::error::Error::write(crate::error::Format::Tiff, &self.path, error.to_string())
        })?;
        Ok(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Block, Channel};
    use grana_base::sync::Cancel;
    use grana_core::{
        Calibration, Extent, Intensity, Level, NoData, Orientation, Spacing, VoxelData,
        VoxelFormat, VoxelSemantics,
    };

    #[test]
    fn tiff_archive_round_trips_orientation_and_display_metadata() {
        let path = std::env::temp_dir().join(format!(
            "grana-tiff-orientation-{}-{}.ome.tif",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let levels = [Level::new(
            Extent::new(4, 4, 1),
            Spacing::new(0.5, 0.5, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [0.2, 0.4, 0.8],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 100.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: VoxelSemantics::Scalar,
        };
        let orientations = [
            Some(Orientation::RightToLeft),
            Some(Orientation::AnteriorToPosterior),
            Some(Orientation::InferiorToSuperior),
        ];
        let display = "convention=neurological; view=slice; axes=0:R/L,1:A/P,2:I/S; left=R; right=L; up=S; down=I";
        let metadata = [(crate::archive::DISPLAY_ORIENTATION, display)];
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U16(vec![1; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        write_archive(
            &path,
            &mut ImageSpec {
                name: "oriented",
                channels: std::slice::from_ref(&channel),
                levels: &levels,
                placement: [0.0; 3],
                frames: 1,
                interval: Some(1.0),
                sample: VoxelFormat::U16,
                calibration: Calibration::Recorded,
                orientations,
                fill: Fill::EveryLevel(&fill),
                cancel: &cancel,
                progress: &mut progress,
                sidecar: None,
                metadata: &metadata,
            },
        )
        .unwrap();
        let image = crate::tiff::Image::open(&path, 0).unwrap();
        assert_eq!(image.pyramid().orientations(), orientations);
        assert_eq!(
            image.annotation(crate::archive::DISPLAY_ORIENTATION),
            Some(display)
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn tiff_archive_writes_empty_tiles() {
        let path = std::env::temp_dir().join(format!(
            "grana-tiff-empty-{}-{}.ome.tif",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let levels = [Level::new(
            Extent::new(4, 4, 1),
            Spacing::new(0.5, 0.5, 1.0),
        )];
        let channel = Channel {
            name: "DAPI",
            tint: [1.0, 1.0, 1.0],
            data: Intensity::new(0.0, 2000.0),
            window: Intensity::new(0.0, 2000.0),
            background: 0.0,
            color_table: None,
            illumination: None,
            appearance: None,
            no_data: NoData::U16(0),
            semantics: VoxelSemantics::Scalar,
        };
        let cancel = Cancel::new();
        let fill = |block: Block| -> Result<VoxelData, String> {
            Ok(VoxelData::U16(vec![0; block.voxels()]))
        };
        let mut progress = |_: usize, _: usize| {};
        write_archive(
            &path,
            &mut ImageSpec {
                name: "empty",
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
        let bytes = std::fs::read(&path).unwrap();
        let ifd = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
        let count = u64::from_le_bytes(bytes[ifd..ifd + 8].try_into().unwrap()) as usize;
        for tag in [324u16, 325u16] {
            let entry = (0..count)
                .map(|index| ifd + 8 + index * 20)
                .find(|at| u16::from_le_bytes(bytes[*at..*at + 2].try_into().unwrap()) == tag)
                .expect("the archive lists its tiles");
            let value = u64::from_le_bytes(bytes[entry + 12..entry + 20].try_into().unwrap());
            assert!(value > 0, "a TIFF tile offset and byte count are positive");
        }
        std::fs::remove_file(&path).unwrap();
    }
}
