use std::path::PathBuf;

use grana_archive::{Channel, Fill, ImageSpec};
use grana_render::Pixels;
use grana_scene::Scene;
use grana_sync::Cancel;
use grana_video::{Recorder, Sequence};
use grana_volume::{Extent, Level, Spacing, VoxelData};

use grana_i18n::Fault;

use crate::quantize::{Depth, Quantizer};

const CHANNELS: [(&str, [f32; 3]); 4] = [
    ("Red", [1.0, 0.0, 0.0]),
    ("Green", [0.0, 1.0, 0.0]),
    ("Blue", [0.0, 0.0, 1.0]),
    ("Alpha", [1.0, 1.0, 1.0]),
];

pub(crate) enum Output {
    Path(PathBuf),
    Picture { pixels: Vec<u8>, size: [u32; 2] },
}

pub(crate) enum Sink {
    Png { path: PathBuf },
    Tiff { path: PathBuf },
    Figure { path: PathBuf },
    Movie { path: PathBuf, recorder: Recorder },
    Sequence { sequence: Sequence },
    Picture { pixels: Option<(Vec<u8>, [u32; 2])> },
}

impl Sink {
    pub(crate) fn push(
        &mut self,
        time: u32,
        picture: Pixels<'_>,
        scene: &Scene,
        physical: f32,
        transparent: bool,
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
                grana_raster::write16_stream(path, size, quantizer.samples(), &mut |line, row| {
                    quantizer.row16(line, picture.row(line), row);
                    Ok(())
                })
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
                        data: grana_volume::Intensity::new(0.0, 1.0),
                        window: grana_volume::Intensity::new(0.0, 1.0),
                        background: 0.0,
                        color_table: None,
                        illumination: None,
                        appearance: None,
                        no_data: grana_volume::NoData::zero(grana_volume::VoxelFormat::U16),
                        semantics: grana_volume::VoxelSemantics::Scalar,
                    })
                    .collect::<Vec<_>>();
                let levels = [Level::new(
                    Extent::new(size[0], size[1], 1),
                    Spacing::new(physical, physical, physical),
                )];
                let fill = |block: grana_archive::Block| -> Result<VoxelData, String> {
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
                grana_format::tiff::write_archive(
                    path,
                    &mut ImageSpec {
                        name: &name,
                        channels: &channels,
                        levels: &levels,
                        placement: [0.0; 3],
                        frames: 1,
                        interval: Some(scene.dataset.frame_interval()),
                        sample: grana_volume::VoxelFormat::U16,
                        calibration: scene.dataset.pyramid().calibration(),
                        fill: Fill::EveryLevel(&fill),
                        cancel: &cancel,
                        progress: &mut progress,
                        sidecar: None,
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
            Self::Movie { recorder, .. } => {
                let quantizer = Quantizer::new(size, 4, Depth::Eight, transparent, true);
                let stride = quantizer.stride();
                let mut frame = vec![0u8; stride * size[1] as usize];
                for (line, row) in frame.chunks_mut(stride).enumerate() {
                    quantizer.row(line as u32, picture.row(line as u32), row);
                }
                recorder
                    .push(frame)
                    .map_err(|error| Fault::external(error.to_string()))
            }
            Self::Sequence { sequence } => {
                let quantizer = Quantizer::new(
                    size,
                    samples(transparent),
                    Depth::Sixteen,
                    transparent,
                    false,
                );
                let png =
                    grana_raster::encode16_stream(size, quantizer.samples(), &mut |line, row| {
                        quantizer.row16(line, picture.row(line), row);
                        Ok(())
                    })
                    .map_err(|error| Fault::external(error.to_string()))?;
                sequence
                    .push(time, &png)
                    .map_err(|error| Fault::external(error.to_string()))
            }
        }
    }

    pub(crate) fn finish(self) -> Result<Output, Fault> {
        match self {
            Self::Png { path } => Ok(Output::Path(path)),
            Self::Tiff { path } => Ok(Output::Path(path)),
            Self::Figure { path } => Ok(Output::Path(path)),
            Self::Movie { path, recorder } => {
                recorder
                    .finish()
                    .map_err(|error| Fault::external(error.to_string()))?;
                Ok(Output::Path(path))
            }
            Self::Sequence { sequence } => sequence
                .finish()
                .map(Output::Path)
                .map_err(|error| Fault::external(error.to_string())),
            Self::Picture { pixels } => {
                let (pixels, size) = pixels.expect("a picture sink stored its frame");
                Ok(Output::Picture { pixels, size })
            }
        }
    }

    pub(crate) fn discard(self) {
        match self {
            Self::Png { path } | Self::Tiff { path } | Self::Figure { path } => {
                remove_partial(&path);
            }
            Self::Movie { path, recorder } => {
                recorder.abort();
                remove_partial(&path);
            }
            Self::Sequence { sequence } => sequence.discard(),
            Self::Picture { .. } => {}
        }
    }
}

fn remove_partial(path: &std::path::Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            grana_log::alert!(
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
