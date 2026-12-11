mod gauge;

use grana_gpu::Pipelines;
use wgpu::{CommandEncoder, Device, TextureFormat};

use crate::temporal::History;
use gauge::{Gauge, Reading};

pub(crate) const DISPLAY_BUDGET: u32 = 256;

pub(crate) const CAPTURE_BUDGET: u32 = 16384;

pub(crate) const TARGET: f32 = 1.0;

pub(crate) const HITS: f32 = 64.0;

fn override_f32(name: &str, fallback: f32) -> f32 {
    static LOCK: std::sync::OnceLock<std::collections::HashMap<String, f32>> =
        std::sync::OnceLock::new();
    let overrides = LOCK.get_or_init(|| {
        let mut overrides = std::collections::HashMap::new();
        for key in ["GRANA_SETTLE_TARGET", "GRANA_SETTLE_HITS"] {
            match std::env::var(key) {
                Ok(text) => match text.trim().parse::<f32>() {
                    Ok(value) if value.is_finite() && value > 0.0 => {
                        overrides.insert(key.to_string(), value);
                    }
                    Ok(value) => {
                        grana_log::alert!(
                            "grana: {key}={text:?} is not a positive finite number ({value}) and is ignored"
                        );
                    }
                    Err(error) => {
                        grana_log::alert!(
                            "grana: {key}={text:?} is not a number and is ignored: {error}"
                        );
                    }
                },
                Err(std::env::VarError::NotPresent) => {}
                Err(std::env::VarError::NotUnicode(text)) => {
                    grana_log::alert!(
                        "grana: {key}={text:?} is not unicode text and is ignored"
                    );
                }
            }
        }
        overrides
    });
    overrides.get(name).copied().unwrap_or(fallback)
}

pub(crate) fn target() -> f32 {
    override_f32("GRANA_SETTLE_TARGET", TARGET)
}

pub(crate) fn hits() -> f32 {
    override_f32("GRANA_SETTLE_HITS", HITS)
}

pub(crate) const QUANTUM: f32 = 256.0;

pub(crate) const SETTLE_FLOOR: u32 = 32;

pub(crate) const SCAN_FLOOR: u32 = 64;

pub(crate) const CAPTURE_BATCH: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refinement {
    Refining { residual: f32, live: u32 },
    Converged { residual: f32 },
    Spent { residual: f32 },
}

impl Default for Refinement {
    fn default() -> Self {
        Self::Refining {
            residual: f32::INFINITY,
            live: u32::MAX,
        }
    }
}

impl Refinement {
    pub fn refined(self) -> bool {
        !matches!(self, Self::Refining { .. })
    }

    fn of(measured: Option<Measured>, budget: u32) -> Self {
        let Some(measured) = measured else {
            return Self::default();
        };
        let tail = (measured.pixels / 1000).max(1);
        match measured.live <= tail {
            true => Self::Converged {
                residual: measured.residual,
            },
            false => match measured.index >= budget {
                true => Self::Spent {
                    residual: measured.residual,
                },
                false => Self::Refining {
                    residual: measured.residual,
                    live: measured.live,
                },
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Measured {
    residual: f32,
    live: u32,
    pixels: u32,
    index: u32,
    frozen: u32,
    stamp: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Stage<'a> {
    pub(crate) history: &'a History,
    pub(crate) region: [u32; 4],
    pub(crate) exposure: f32,
    pub(crate) transparent: bool,
    pub(crate) stamp: u64,
    pub(crate) index: u32,
}

pub(crate) struct Residual {
    gauge: Gauge,
    generation: u64,
    measured: Option<Measured>,
    staged: Option<u64>,
}

impl Residual {
    pub(crate) fn new(device: &Device, format: TextureFormat, pipelines: &Pipelines) -> Self {
        Self {
            gauge: Gauge::new(device, code_values(format), pipelines),
            generation: 0,
            measured: None,
            staged: None,
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.measured = None;
    }

    pub(crate) fn stamp(&self) -> Option<u64> {
        self.measured.map(|measured| measured.stamp)
    }

    pub(crate) fn outstanding(&self) -> Option<u32> {
        self.gauge.outstanding()
    }

    pub(crate) fn stage(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        encoder: &mut CommandEncoder,
        stage: Stage<'_>,
    ) {
        let Stage {
            history,
            region,
            exposure,
            transparent,
            stamp,
            index,
        } = stage;
        assert!(
            self.outstanding().is_none(),
            "a measured sample reads back before it stages the next measurement"
        );
        assert!(stamp != 0, "a measured frame carries its stamp");
        self.staged = Some(stamp);
        self.gauge.stage(
            device,
            upload,
            encoder,
            history,
            gauge::Measure {
                region,
                exposure,
                transparent,
                generation: self.generation,
                stamp,
                index,
            },
        );
    }

    pub(crate) fn poll(&mut self, device: &Device, poll: grana_gpu::Poll) -> Result<bool, String> {
        let Some(reading) = self.gauge.poll(device, poll)? else {
            return Ok(false);
        };
        let staged = self.staged.take();
        if reading.generation != self.generation || Some(reading.stamp) != staged {
            return Ok(false);
        }
        self.measured = Some(measured(&reading));
        Ok(true)
    }

    pub(crate) fn submitted(&mut self, index: wgpu::SubmissionIndex) {
        self.gauge.submitted(index);
    }

    pub(crate) fn register(&mut self) {
        self.gauge.register();
    }

    pub(crate) fn refinement(&self, budget: u32) -> Refinement {
        Refinement::of(self.measured, budget)
    }

    pub(crate) fn frozen(&self) -> u32 {
        self.measured.map_or(0, |measured| measured.frozen)
    }
}

fn measured(reading: &Reading) -> Measured {
    Measured {
        residual: reading.tally.residual(),
        live: reading.tally.live(),
        pixels: reading
            .pixels
            .try_into()
            .expect("a residual region covers fewer than four billion pixels"),
        index: reading.index,
        frozen: reading.tally.frozen(),
        stamp: reading.stamp,
    }
}

pub(crate) fn code_values(format: TextureFormat) -> f32 {
    match format {
        TextureFormat::Bgra8Unorm
        | TextureFormat::Bgra8UnormSrgb
        | TextureFormat::Rgba8Unorm
        | TextureFormat::Rgba8UnormSrgb => 255.0,
        other => panic!("the presented surface holds eight bit codes, not {other:?}"),
    }
}
