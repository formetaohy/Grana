use std::time::Duration;

use grana_editor::{FrameTiming, GpuFrame, Workspace};

const REPORT: u64 = 60;

#[derive(Default)]
pub(super) struct Profiling {
    pump: Duration,
    ui: Duration,
    draw: Duration,
    tick: u64,
}

impl Profiling {
    pub(super) fn record(&mut self, pump: Duration, ui: Duration, draw: Duration) {
        self.pump = pump;
        self.ui = ui;
        self.draw = draw;
    }

    pub(super) fn publish(
        &mut self,
        workspace: &mut Workspace,
        gpu: Option<grana_render::Profile>,
    ) {
        if !workspace.settings.profiling {
            workspace.timing = None;
            workspace.clear_profiling();
            return;
        }
        let timing = FrameTiming {
            gpu: gpu.map(|profile| GpuFrame {
                prepare: profile.prepare,
                render: profile.render,
                samples: profile.samples,
                converge: profile.converge,
                present: profile.present,
                total: profile.total,
            }),
            pump: millis(self.pump),
            ui: millis(self.ui),
            draw: millis(self.draw),
        };
        self.tick += 1;
        if self.tick.is_multiple_of(REPORT) {
            if let Some(gpu) = timing.gpu {
                grana_log::info!(
                    target: "grana::frame",
                    total = gpu.total,
                    prepare = gpu.prepare,
                    render = gpu.render,
                    samples = gpu.samples,
                    converge = gpu.converge,
                    present = gpu.present,
                    pump = timing.pump,
                    ui = timing.ui,
                    draw = timing.draw,
                    "the frame reports its segmented time"
                );
            }
            if let Some(statistics) = workspace.statistics {
                grana_log::info!(
                    target: "grana::stream",
                    plans = statistics.plans,
                    blocked_frames = statistics.waits,
                    uploads = statistics.uploads,
                    superseded = statistics.superseded,
                    discarded_bytes = statistics.discarded,
                    payload_bytes = statistics.payload,
                    evictions = statistics.evictions,
                    prefetched = statistics.prefetched,
                    prefetch_hits = statistics.prefetch_hits,
                    atlas_bytes = statistics.atlas,
                    records_bytes = statistics.records,
                    resident_bricks = statistics.resident,
                    times = statistics.times,
                    "the renderer reports the bricks it holds"
                );
            }
        }
        workspace.timing = Some(timing);
        workspace.record_profiling();
    }
}

fn millis(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1.0e3
}
