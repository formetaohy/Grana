use std::path::PathBuf;
use std::time::Instant;

use grana_base::sync::Cancel;
use grana_core::{Extent, Level, ORIENTATION_KEY, Spacing, VoxelData};
use grana_format::archive::{Channel, Fill, ImageSpec};
use grana_render::Pixels;
use grana_scene::Scene;
use grana_video::{MovieFrames, Sequence, Timing, encode_rgba_png_with_text};
use rayon::prelude::*;

use grana_base::fault::Fault;

use crate::quantize::{Depth, Quantizer};

const CHANNELS: [(&str, [f32; 3]); 4] = [
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
    ("Alpha", [1.0, 1.0, 1.0]),
];

const CHUNK_BYTES: u64 = 64 << 20;

const MAX_CHUNK: usize = 8;

pub(crate) enum Output {
    Path(PathBuf),
    Picture { pixels: Vec<u8>, size: [u32; 2] },
}

pub(crate) enum Sink {
    Png {
        path: PathBuf,
    },
    Tiff {
        path: PathBuf,
    },
    Figure {
        path: PathBuf,
    },
    Movie {
        frames: MovieFrames,
        pending: Vec<(u32, Vec<u8>, String)>,
        size: [u32; 2],
        transparent: bool,
        timing: Timing,
    },
    Sequence {
        sequence: Sequence,
        pending: Vec<(u32, Vec<u16>, String)>,
        size: [u32; 2],
        samples: usize,
        transparent: bool,
        timing: Timing,
    },
    Frames {
        directory: PathBuf,
        stem: String,
        transparent: bool,
        next: u32,
        timing: Timing,
    },
    Picture {
        pixels: Option<(Vec<u8>, [u32; 2])>,
    },
}

fn chunk_limit(size: [u32; 2], bytes_per_pixel: u64) -> usize {
    let frame = u64::from(size[0]) * u64::from(size[1]) * bytes_per_pixel;
    (CHUNK_BYTES / frame.max(1)).clamp(1, MAX_CHUNK as u64) as usize
}

fn quantize16(picture: Pixels<'_>, size: [u32; 2], samples: usize, transparent: bool) -> Vec<u16> {
    let quantizer = Quantizer::new(size, samples, Depth::Sixteen, transparent, false);
    let stride = quantizer.stride();
    let mut data = vec![0u16; stride * size[1] as usize];
    for (line, row) in data.chunks_mut(stride).enumerate() {
        quantizer.row16(line as u32, picture.row(line as u32), row);
    }
    data
}

fn flush_sequence(
    sequence: &mut Sequence,
    pending: &mut Vec<(u32, Vec<u16>, String)>,
    size: [u32; 2],
    samples: usize,
    timing: &mut Timing,
) -> Result<(), Fault> {
    if pending.is_empty() {
        return Ok(());
    }
    let stride = size[0] as usize * samples;
    let started = Instant::now();
    let encoded = pending
        .par_iter()
        .map(|(time, data, orientation)| {
            let png = grana_graphics::encode16_stream(
                size,
                samples,
                &mut |line, out| {
                    let start = line as usize * stride;
                    out.copy_from_slice(&data[start..start + stride]);
                    Ok(())
                },
                Some((ORIENTATION_KEY, orientation.as_str())),
            )
            .map_err(|error| Fault::external(error.to_string()))?;
            Ok((*time, png))
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    timing.encode_ms += started.elapsed().as_secs_f64() * 1.0e3;
    timing.chunks += 1;
    let started = Instant::now();
    for (time, png) in encoded {
        sequence
            .push(time, &png)
            .map_err(|error| Fault::external(error.to_string()))?;
    }
    timing.write_ms += started.elapsed().as_secs_f64() * 1.0e3;
    pending.clear();
    Ok(())
}

fn flush_movie(
    frames: &mut MovieFrames,
    pending: &mut Vec<(u32, Vec<u8>, String)>,
    size: [u32; 2],
    timing: &mut Timing,
) -> Result<(), Fault> {
    if pending.is_empty() {
        return Ok(());
    }
    let started = Instant::now();
    let encoded = pending
        .par_iter()
        .map(|(time, rgba, orientation)| {
            encode_rgba_png_with_text(size, rgba, Some((ORIENTATION_KEY, orientation.as_str())))
                .map(|png| (*time, png))
                .map_err(|error| Fault::external(error.to_string()))
        })
        .collect::<Result<Vec<_>, Fault>>()?;
    timing.encode_ms += started.elapsed().as_secs_f64() * 1.0e3;
    timing.chunks += 1;
    let started = Instant::now();
    for (time, png) in encoded {
        frames
            .push_png(time, &png)
            .map_err(|error| Fault::external(error.to_string()))?;
    }
    timing.write_ms += started.elapsed().as_secs_f64() * 1.0e3;
    pending.clear();
    Ok(())
}

impl Sink {
    pub(crate) fn timing(&self) -> Timing {
        match self {
            Self::Movie { timing, .. }
            | Self::Sequence { timing, .. }
            | Self::Frames { timing, .. } => *timing,
            Self::Png { .. } | Self::Tiff { .. } | Self::Figure { .. } | Self::Picture { .. } => {
                Timing::default()
            }
        }
    }

    pub(crate) fn push(
        &mut self,
        time: u32,
        picture: Pixels<'_>,
        scene: &Scene,
        physical: f32,
        transparent: bool,
        orientation: &str,
    ) -> Result<(), Fault> {
        let size = picture.size();
        match self {
            Self::Png { path } => {
                let quantizer = Quantizer::new(
                    size,
                    samples(transparent),
                    Depth::Sixteen,
                    transparent,
                    false,
                );
                grana_graphics::write16_stream(
                    path,
                    size,
                    quantizer.samples(),
                    &mut |line, row| {
                        quantizer.row16(line, picture.row(line), row);
                        Ok(())
                    },
                    Some((ORIENTATION_KEY, orientation)),
                )
                .map_err(|error| Fault::Write {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })
            }
            Self::Tiff { path } => {
                let name = picture_name(scene, time);
                let samples = samples(transparent);
                let channels = CHANNELS[..samples]
                    .iter()
                    .map(|(name, tint)| Channel {
                        name,
                        tint: *tint,
                        data: grana_core::Intensity::new(0.0, 1.0),
                        window: grana_core::Intensity::new(0.0, 1.0),
                        background: 0.0,
                        color_table: None,
                        illumination: None,
                        appearance: None,
                        no_data: grana_core::NoData::zero(grana_core::VoxelFormat::U16),
                        semantics: grana_core::VoxelSemantics::Scalar,
                    })
                    .collect::<Vec<_>>();
                let levels = [Level::new(
                    Extent::new(size[0], size[1], 1),
                    Spacing::new(physical, physical, physical),
                )];
                let fill = |block: grana_format::archive::Block| -> Result<VoxelData, String> {
                    let extent = block.extent;
                    let origin = block.origin;
                    let mut values = vec![0u16; block.voxels()];
                    for line in 0..extent[1] {
                        let row = picture.row(origin[1] + line).as_chunks::<16>().0;
                        let start = line as usize * extent[0] as usize;
                        let held = &mut values[start..start + extent[0] as usize];
                        for (value, texel) in held.iter_mut().zip(&row[origin[0] as usize..]) {
                            let sample = f32::from_le_bytes(
                                texel[block.channel * 4..block.channel * 4 + 4]
                                    .try_into()
                                    .expect("a picture sample spans four bytes"),
                            );
                            *value = (sample * f32::from(u16::MAX))
                                .round()
                                .clamp(0.0, f32::from(u16::MAX))
                                as u16;
                        }
                    }
                    Ok(VoxelData::U16(values))
                };
                let cancel = Cancel::new();
                let mut progress = |_: usize, _: usize| {};
                let metadata = [(grana_format::archive::DISPLAY_ORIENTATION, orientation)];
                grana_format::tiff::write_archive(
                    path,
                    &mut ImageSpec {
                        name: &name,
                        channels: &channels,
                        levels: &levels,
                        placement: [0.0; 3],
                        frames: 1,
                        interval: Some(scene.dataset.frame_interval()),
                        sample: grana_core::VoxelFormat::U16,
                        calibration: scene.dataset.pyramid().calibration(),
                        orientations: scene.dataset.pyramid().orientations(),
                        fill: Fill::EveryLevel(&fill),
                        cancel: &cancel,
                        progress: &mut progress,
                        sidecar: None,
                        metadata: &metadata,
                    },
                )
                .map(|_| ())
                .map_err(|error| Fault::external(error.to_string()))
            }
            Self::Figure { .. } => {
                unreachable!("a vector figure is written from the resolved frame")
            }
            Self::Picture { pixels } => {
                *pixels = Some((crate::quantize::rgba8(picture, transparent), size));
                Ok(())
            }
            Self::Movie {
                frames,
                pending,
                size,
                transparent,
                timing,
            } => {
                let rgba = crate::quantize::rgba8(picture, *transparent);
                pending.push((time, rgba, orientation.to_string()));
                if pending.len() >= chunk_limit(*size, 4) {
                    flush_movie(frames, pending, *size, timing)?;
                }
                Ok(())
            }
            Self::Sequence {
                sequence,
                pending,
                size,
                samples,
                transparent,
                timing,
            } => {
                let data = quantize16(picture, *size, *samples, *transparent);
                pending.push((time, data, orientation.to_string()));
                if pending.len() >= chunk_limit(*size, (*samples as u64) * 2) {
                    flush_sequence(sequence, pending, *size, *samples, timing)?;
                }
                Ok(())
            }
            Self::Frames {
                directory,
                stem,
                transparent,
                next,
                timing,
            } => {
                let started = Instant::now();
                let rgba = crate::quantize::rgba8(picture, *transparent);
                let png =
                    encode_rgba_png_with_text(size, &rgba, Some((ORIENTATION_KEY, orientation)))
                        .map_err(|error| Fault::external(error.to_string()))?;
                timing.encode_ms += started.elapsed().as_secs_f64() * 1.0e3;
                let started = Instant::now();
                let path = directory.join(format!("{stem}-{:04}-t{time:04}.png", *next));
                *next += 1;
                grana_file::write(&path, &png).map_err(|error| Fault::Write {
                    path: path.display().to_string(),
                    detail: error.to_string(),
                })?;
                timing.write_ms += started.elapsed().as_secs_f64() * 1.0e3;
                Ok(())
            }
        }
    }

    pub(crate) fn finish(self) -> Result<(Output, Timing), Fault> {
        match self {
            Self::Png { path } => Ok((Output::Path(path), Timing::default())),
            Self::Tiff { path } => Ok((Output::Path(path), Timing::default())),
            Self::Figure { path } => Ok((Output::Path(path), Timing::default())),
            Self::Movie {
                mut frames,
                mut pending,
                size,
                timing: mut elapsed,
                ..
            } => {
                flush_movie(&mut frames, &mut pending, size, &mut elapsed)?;
                let (path, movie) = frames
                    .finish()
                    .map_err(|error| Fault::external(error.to_string()))?;
                elapsed.add(movie);
                Ok((Output::Path(path), elapsed))
            }
            Self::Sequence {
                mut sequence,
                mut pending,
                size,
                samples,
                timing: mut elapsed,
                ..
            } => {
                flush_sequence(&mut sequence, &mut pending, size, samples, &mut elapsed)?;
                let path = sequence
                    .finish()
                    .map_err(|error| Fault::external(error.to_string()))?;
                Ok((Output::Path(path), elapsed))
            }
            Self::Frames {
                directory, timing, ..
            } => Ok((Output::Path(directory), timing)),
            Self::Picture { pixels } => {
                let (pixels, size) = pixels.expect("a picture sink stored its frame");
                Ok((Output::Picture { pixels, size }, Timing::default()))
            }
        }
    }

    pub(crate) fn discard(self) {
        match self {
            Self::Png { path } | Self::Tiff { path } | Self::Figure { path } => {
                remove_partial(&path);
            }
            Self::Movie {
                mut frames,
                mut pending,
                size,
                timing: mut elapsed,
                ..
            } => {
                let _ = flush_movie(&mut frames, &mut pending, size, &mut elapsed);
            }
            Self::Sequence {
                mut sequence,
                mut pending,
                size,
                samples,
                timing: mut elapsed,
                ..
            } => {
                let _ = flush_sequence(&mut sequence, &mut pending, size, samples, &mut elapsed);
                sequence.discard();
            }
            Self::Frames { .. } | Self::Picture { .. } => {}
        }
    }
}

fn remove_partial(path: &std::path::Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            grana_base::alert!(
                "the partial export `{}` could not be removed: {error}",
                path.display()
            );
        }
    }
}

fn samples(transparent: bool) -> usize {
    if transparent { 4 } else { 3 }
}

fn picture_name(scene: &Scene, time: u32) -> String {
    if scene.dataset.frame_count() > 1 {
        format!("{} · t={time}", scene.dataset.name())
    } else {
        scene.dataset.name().to_string()
    }
}
