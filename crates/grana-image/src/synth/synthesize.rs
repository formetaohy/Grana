use std::path::Path;

use grana_core::{Calibration, Extent, Intensity, Level, Spacing, VoxelData, VoxelFormat};
use grana_format::archive::{Block, Channel, Fill, ImageSpec};
use serde::Deserialize;
use thiserror::Error;

use crate::synth::Signal;

#[derive(Debug, Error)]
pub enum Error {
    #[error("failed to read {0}: {1}")]
    Read(String, String),
    #[error("failed to parse {0}: {1}")]
    Parse(String, String),
    #[error("{0}")]
    Write(String),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Format {
    U8,
    U16,
    F32,
}

impl Format {
    fn format(self) -> VoxelFormat {
        match self {
            Self::U8 => VoxelFormat::U8,
            Self::U16 => VoxelFormat::U16,
            Self::F32 => VoxelFormat::F32,
        }
    }

    fn encode(self, unit: f32) -> f64 {
        let clamped = unit.clamp(0.0, 1.0);
        match self {
            Self::U8 => f64::from((clamped * 255.0).round() as u8),
            Self::U16 => f64::from((clamped * 65535.0).round() as u16),
            Self::F32 => clamped as f64,
        }
    }

    fn ceiling(self) -> f32 {
        match self {
            Self::U8 => 255.0,
            Self::U16 => 65535.0,
            Self::F32 => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Pyramid {
    Derived,
    Analytic,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    name: String,
    extent: [u32; 3],
    spacing: [f32; 3],
    format: Format,
    pyramid: Option<Pyramid>,
    tint: Option<[f32; 3]>,
    signal: Signal,
}

impl Spec {
    fn levels(&self) -> Vec<Level> {
        let extent = Extent::new(self.extent[0], self.extent[1], self.extent[2]);
        let spacing = Spacing::new(self.spacing[0], self.spacing[1], self.spacing[2]);
        let mut levels = vec![Level::new(extent, spacing)];
        while levels
            .last()
            .expect("a pyramid holds a level")
            .extent()
            .max_dimension()
            > 32
        {
            levels.push(levels.last().expect("a pyramid holds a level").coarser());
        }
        levels
    }

    fn value(&self, block: Block, at: [u32; 3]) -> f32 {
        let level = self.level_scale(block.level);
        let position = [
            level[0] * (block.origin[0] + at[0]) as f32,
            level[1] * (block.origin[1] + at[1]) as f32,
            level[2] * (block.origin[2] + at[2]) as f32,
        ];
        self.signal.value(position, self.extent)
    }

    fn level_scale(&self, level: usize) -> [f32; 3] {
        let levels = self.levels();
        let target = levels
            .get(level)
            .copied()
            .unwrap_or_else(|| *levels.last().expect("a pyramid holds a level"));
        let finest = levels[0];
        [
            target.spacing().x() / finest.spacing().x(),
            target.spacing().y() / finest.spacing().y(),
            target.spacing().z() / finest.spacing().z(),
        ]
    }

    fn fill(&self, block: Block) -> Result<VoxelData, String> {
        let mut units = Vec::with_capacity(block.voxels());
        for z in 0..block.extent[2] {
            for y in 0..block.extent[1] {
                for x in 0..block.extent[0] {
                    units.push(self.value(block, [x, y, z]));
                }
            }
        }
        Ok(match self.format {
            Format::U8 => VoxelData::U8(
                units
                    .iter()
                    .map(|unit| Format::U8.encode(*unit) as u8)
                    .collect(),
            ),
            Format::U16 => VoxelData::U16(
                units
                    .iter()
                    .map(|unit| Format::U16.encode(*unit) as u16)
                    .collect(),
            ),
            Format::F32 => VoxelData::F32(
                units
                    .iter()
                    .map(|unit| Format::F32.encode(*unit) as f32)
                    .collect(),
            ),
        })
    }
}

pub fn check_file(spec: &Path) -> Result<(), Error> {
    let text = std::fs::read_to_string(spec)
        .map_err(|error| Error::Read(spec.display().to_string(), error.to_string()))?;
    let parsed: Spec = toml::from_str(&text)
        .map_err(|error| Error::Parse(spec.display().to_string(), error.to_string()))?;
    if Extent::checked(parsed.extent[0], parsed.extent[1], parsed.extent[2]).is_none() {
        return Err(Error::Write(
            "the synthetic extent is outside the supported range".to_string(),
        ));
    }
    Ok(())
}

pub fn synthesize_file(spec: &Path, output: &Path) -> Result<(), Error> {
    let cancel = grana_base::sync::Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    synthesize_file_with(spec, output, &cancel, &mut progress)
}

pub fn synthesize_file_with(
    spec: &Path,
    output: &Path,
    cancel: &grana_base::sync::Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Error> {
    synthesize_file_run(spec, output, None, cancel, progress).map(|_| ())
}

pub fn synthesize_file_resumable(
    spec: &Path,
    output: &Path,
    fingerprint: &str,
    resume: bool,
    cancel: &grana_base::sync::Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<u64, Error> {
    synthesize_file_run(
        spec,
        output,
        Some(grana_format::zarr::Resume::new(fingerprint, resume)),
        cancel,
        progress,
    )
}

fn synthesize_file_run(
    spec: &Path,
    output: &Path,
    checkpoint: Option<grana_format::zarr::Resume<'_>>,
    cancel: &grana_base::sync::Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<u64, Error> {
    let text = std::fs::read_to_string(spec)
        .map_err(|error| Error::Read(spec.display().to_string(), error.to_string()))?;
    let parsed: Spec = toml::from_str(&text)
        .map_err(|error| Error::Parse(spec.display().to_string(), error.to_string()))?;
    synthesize_run(&parsed, output, checkpoint, cancel, progress)
}

pub fn synthesize(spec: &Spec, output: &Path) -> Result<(), Error> {
    let cancel = grana_base::sync::Cancel::new();
    let mut progress = |_: usize, _: usize| {};
    synthesize_with(spec, output, &cancel, &mut progress)
}

pub fn synthesize_with(
    spec: &Spec,
    output: &Path,
    cancel: &grana_base::sync::Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Error> {
    synthesize_run(spec, output, None, cancel, progress).map(|_| ())
}

fn synthesize_run(
    spec: &Spec,
    output: &Path,
    checkpoint: Option<grana_format::zarr::Resume<'_>>,
    cancel: &grana_base::sync::Cancel,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<u64, Error> {
    if Extent::checked(spec.extent[0], spec.extent[1], spec.extent[2]).is_none() {
        return Err(Error::Write(
            "the synthetic extent is outside the supported range".to_string(),
        ));
    }
    let levels = spec.levels();
    let pyramid = spec.pyramid.unwrap_or(Pyramid::Derived);
    let filler = |block: Block| spec.fill(block);
    let fill = match pyramid {
        Pyramid::Derived => Fill::FinestLevel(&filler),
        Pyramid::Analytic => Fill::EveryLevel(&filler),
    };
    let ceiling = spec.format.ceiling();
    let sample = spec.format.format();
    let channel = Channel {
        name: "Synthetic",
        tint: spec.tint.unwrap_or([0.8, 0.8, 0.8]),
        data: Intensity::new(0.0, ceiling),
        window: Intensity::new(0.0, ceiling),
        background: 0.0,
        color_table: None,
        illumination: None,
        appearance: None,
        no_data: grana_core::NoData::zero(sample),
        semantics: grana_core::VoxelSemantics::Scalar,
    };
    let mut image = ImageSpec {
        name: &spec.name,
        channels: std::slice::from_ref(&channel),
        levels: &levels,
        placement: [0.0; 3],
        frames: 1,
        interval: Some(1.0),
        sample,
        calibration: Calibration::Declared,
        orientations: [None; 3],
        fill,
        cancel,
        progress,
        sidecar: None,
        metadata: &[],
    };
    let written = match checkpoint {
        Some(resume) => grana_format::zarr::write_image_resumable(output, &mut image, resume),
        None => grana_format::zarr::write_image(output, &mut image),
    }
    .map_err(|error| Error::Write(error.to_string()))?;
    Ok(written.resumed())
}
