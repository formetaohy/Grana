mod gauge;

use grana_gpu::Pipelines;
use wgpu::{CommandEncoder, Device, TextureFormat};

use crate::temporal::History;
use gauge::{Gauge, Reading};

pub(crate) const CAPTURE_BUDGET: u32 = 16384;

pub(crate) const INTERACTIVE_BUDGET: u32 = 64;

pub(crate) const TARGET: f32 = 1.0;

pub(crate) fn target() -> f32 {
    static VALUE: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *VALUE.get_or_init(|| match std::env::var("GRANA_SETTLE_TARGET") {
        Ok(text) => match text.trim().parse::<f32>() {
            Ok(value) if value.is_finite() && value > 0.0 => value,
            Ok(value) => {
                grana_log::alert!(
                    "grana: GRANA_SETTLE_TARGET={text:?} is not a positive finite number ({value}) and is ignored"
                );
                TARGET
            }
            Err(error) => {
                grana_log::alert!(
                    "grana: GRANA_SETTLE_TARGET={text:?} is not a number and is ignored: {error}"
                );
                TARGET
            }
        },
        Err(std::env::VarError::NotPresent) => TARGET,
        Err(std::env::VarError::NotUnicode(text)) => {
            grana_log::alert!(
                "grana: GRANA_SETTLE_TARGET={text:?} is not unicode text and is ignored"
            );
            TARGET
        }
    })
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
        matches!(self, Self::Converged { .. })
    }

    pub fn terminal(self) -> bool {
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

struct Schedule {
    checkpoint: u32,
}

impl Schedule {
    fn new() -> Self {
        Self {
            checkpoint: SETTLE_FLOOR,
        }
    }

    fn due(&self, index: u32) -> bool {
        index >= self.checkpoint
    }

    fn stride(&mut self, index: u32) {
        self.checkpoint = index.saturating_mul(2).max(SETTLE_FLOOR);
    }

    fn reset(&mut self) {
        self.checkpoint = SETTLE_FLOOR;
    }
}

pub(crate) struct Residual {
    gauge: Gauge,
    generation: u64,
    measured: Option<Measured>,
    staged: Option<u64>,
    schedule: Schedule,
}

impl Residual {
    pub(crate) fn new(device: &Device, format: TextureFormat, pipelines: &Pipelines) -> Self {
        Self {
            gauge: Gauge::new(device, code_values(format), pipelines),
            generation: 0,
            measured: None,
            staged: None,
            schedule: Schedule::new(),
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.measured = None;
        self.schedule.reset();
    }

    pub(crate) fn due(&self, index: u32) -> bool {
        self.schedule.due(index)
    }

    pub(crate) fn live(&self) -> Option<(u64, u32)> {
        self.measured
            .map(|measured| (u64::from(measured.pixels), measured.live))
    }

    pub(crate) fn stride(&mut self, index: u32) {
        self.schedule.stride(index);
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
        transfer: &mut grana_gpu::Transfer,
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
            transfer,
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

    pub(crate) fn exhausted(&self, budget: u32) -> Refinement {
        match self.refinement(budget) {
            Refinement::Refining { residual, .. } => Refinement::Spent { residual },
            other => other,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(live: u32, index: u32) -> Measured {
        Measured {
            residual: 2.5,
            live,
            pixels: 100_000,
            index,
            frozen: 0,
            stamp: 1,
        }
    }

    #[test]
    fn spent_is_terminal_without_claiming_convergence() {
        let spent = Refinement::of(Some(measured(500, 300)), 256);
        assert_eq!(spent, Refinement::Spent { residual: 2.5 });
        assert!(!spent.refined());
        assert!(spent.terminal());
    }

    #[test]
    fn converged_is_refined_and_terminal() {
        let converged = Refinement::of(Some(measured(3, 64)), 256);
        assert_eq!(converged, Refinement::Converged { residual: 2.5 });
        assert!(converged.refined() && converged.terminal());
    }

    #[test]
    fn refining_is_neither_refined_nor_terminal() {
        let refining = Refinement::of(Some(measured(500, 64)), 256);
        assert_eq!(
            refining,
            Refinement::Refining {
                residual: 2.5,
                live: 500
            }
        );
        assert!(!refining.refined() && !refining.terminal());
        assert_eq!(Refinement::of(None, 256), Refinement::default());
    }

    #[test]
    fn a_measurement_checkpoint_doubles_after_every_crossing() {
        let mut schedule = Schedule::new();
        assert!(!schedule.due(SETTLE_FLOOR - 1));
        assert!(schedule.due(SETTLE_FLOOR));
        schedule.stride(SETTLE_FLOOR);
        assert!(!schedule.due(SETTLE_FLOOR * 2 - 1));
        assert!(schedule.due(SETTLE_FLOOR * 2));
        schedule.stride(SETTLE_FLOOR * 2);
        assert!(!schedule.due(SETTLE_FLOOR * 2 + 7));
        schedule.reset();
        assert!(schedule.due(SETTLE_FLOOR));
        assert!(!schedule.due(SETTLE_FLOOR - 1));
    }

    #[test]
    fn a_batched_index_still_crosses_every_doubled_checkpoint() {
        let mut schedule = Schedule::new();
        let mut measured = Vec::new();
        let mut index = 1u32;
        while index < 1200 {
            if schedule.due(index) {
                measured.push(index);
                schedule.stride(index);
            }
            index += 8;
        }
        let mut last = 0u32;
        for hit in &measured {
            assert!(*hit >= last.saturating_mul(2).max(SETTLE_FLOOR));
            last = *hit;
        }
        assert!(measured.len() >= 4);
        assert!(last >= 512);
    }
}
