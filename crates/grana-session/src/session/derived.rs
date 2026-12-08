use std::sync::Arc;

use grana_optics::Psf;
use grana_pipeline::Channels;
use grana_scene::Term;
use grana_volume::Intensity;

use crate::task::Task;

pub(super) enum PendingChannel {
    AddRestore {
        channels: Arc<Channels>,
        source: usize,
        name: String,
        tint: [f32; 3],
        psf: Psf,
        iterations: u32,
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    AddRatio {
        channels: Arc<Channels>,
        numerator: usize,
        denominator: usize,
        name: String,
        tint: [f32; 3],
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    SetRatio {
        channels: Arc<Channels>,
        channel: usize,
        numerator: usize,
        denominator: usize,
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    AddArithmetic {
        channels: Arc<Channels>,
        terms: Vec<Term>,
        offset: f32,
        name: String,
        tint: [f32; 3],
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    SetArithmetic {
        channels: Arc<Channels>,
        channel: usize,
        name: String,
        terms: Vec<Term>,
        offset: f32,
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    AddBleach {
        channels: Arc<Channels>,
        source: usize,
        name: String,
        tint: [f32; 3],
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
}

impl PendingChannel {
    pub(super) fn task(&self) -> &Task<Result<Intensity, grana_i18n::Fault>> {
        match self {
            Self::AddRestore { task, .. } => task,
            Self::AddRatio { task, .. } => task,
            Self::SetRatio { task, .. } => task,
            Self::AddArithmetic { task, .. } => task,
            Self::SetArithmetic { task, .. } => task,
            Self::AddBleach { task, .. } => task,
        }
    }

    pub(super) fn channels(&self) -> &Arc<Channels> {
        match self {
            Self::AddRestore { channels, .. } => channels,
            Self::AddRatio { channels, .. } => channels,
            Self::SetRatio { channels, .. } => channels,
            Self::AddArithmetic { channels, .. } => channels,
            Self::SetArithmetic { channels, .. } => channels,
            Self::AddBleach { channels, .. } => channels,
        }
    }
}

pub(super) fn calibrate(
    channels: Arc<Channels>,
    work: impl FnOnce(&Channels) -> Result<Intensity, grana_i18n::Fault> + Send + 'static,
) -> Task<Result<Intensity, grana_i18n::Fault>> {
    Task::spawn(grana_exec::Role::Compute, move |cancel, sink| {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        sink(work(&channels));
    })
}
