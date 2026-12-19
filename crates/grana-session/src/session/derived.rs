use std::sync::Arc;

use grana_optics::Psf;
use grana_pipeline::Channels;
use grana_scene::{PixelModel, Term};
use grana_volume::Intensity;

use crate::task::Task;

pub(super) struct UnmixedChannel {
    pub name: String,
    pub tint: [f32; 3],
    pub terms: Vec<Term>,
}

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
    AddEnhance {
        channels: Arc<Channels>,
        source: usize,
        name: String,
        tint: [f32; 3],
        kind: grana_scene::EnhanceKind,
        sigma: f32,
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    SetEnhance {
        channels: Arc<Channels>,
        channel: usize,
        source: usize,
        kind: grana_scene::EnhanceKind,
        sigma: f32,
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    AddBleach {
        channels: Arc<Channels>,
        source: usize,
        name: String,
        tint: [f32; 3],
        task: Task<Result<Intensity, grana_i18n::Fault>>,
    },
    AddUnmix {
        channels: Arc<Channels>,
        rows: Vec<UnmixedChannel>,
        task: Task<Result<Vec<Intensity>, grana_i18n::Fault>>,
    },
    TrainPixelClassifier {
        channels: Arc<Channels>,
        channel: usize,
        name: String,
        spec: grana_scene::PixelClassifierSpec,
        task: Task<Result<PixelModel, grana_i18n::Fault>>,
    },
}

pub(super) enum ChannelOutcome {
    Intensity(Intensity),
    Intensities(Vec<Intensity>),
    Model(PixelModel),
}

impl PendingChannel {
    pub(super) fn poll(&self) -> crate::task::Poll<Result<ChannelOutcome, grana_i18n::Fault>> {
        use crate::task::Poll;
        match self {
            Self::AddUnmix { task, .. } => {
                match crate::task::folded(task.poll(), "unmixed channels") {
                    Poll::Event(outcome) => Poll::Event(outcome.map(ChannelOutcome::Intensities)),
                    Poll::Empty => Poll::Empty,
                    Poll::Closed => Poll::Closed,
                }
            }
            Self::TrainPixelClassifier { task, .. } => {
                match crate::task::folded(task.poll(), "a pixel classifier") {
                    Poll::Event(outcome) => Poll::Event(outcome.map(ChannelOutcome::Model)),
                    Poll::Empty => Poll::Empty,
                    Poll::Closed => Poll::Closed,
                }
            }
            Self::AddRestore { task, .. }
            | Self::AddRatio { task, .. }
            | Self::SetRatio { task, .. }
            | Self::AddArithmetic { task, .. }
            | Self::SetArithmetic { task, .. }
            | Self::AddEnhance { task, .. }
            | Self::SetEnhance { task, .. }
            | Self::AddBleach { task, .. } => {
                match crate::task::folded(task.poll(), "a derived channel") {
                    Poll::Event(outcome) => Poll::Event(outcome.map(ChannelOutcome::Intensity)),
                    Poll::Empty => Poll::Empty,
                    Poll::Closed => Poll::Closed,
                }
            }
        }
    }

    pub(super) fn channels(&self) -> &Arc<Channels> {
        match self {
            Self::AddRestore { channels, .. } => channels,
            Self::AddRatio { channels, .. } => channels,
            Self::SetRatio { channels, .. } => channels,
            Self::AddArithmetic { channels, .. } => channels,
            Self::SetArithmetic { channels, .. } => channels,
            Self::AddEnhance { channels, .. } => channels,
            Self::SetEnhance { channels, .. } => channels,
            Self::AddBleach { channels, .. } => channels,
            Self::AddUnmix { channels, .. } => channels,
            Self::TrainPixelClassifier { channels, .. } => channels,
        }
    }
}

pub(super) fn calibrate<T: Send + 'static>(
    channels: Arc<Channels>,
    work: impl FnOnce(&Channels, &grana_exec::Cancel) -> Result<T, grana_i18n::Fault> + Send + 'static,
) -> Task<Result<T, grana_i18n::Fault>> {
    Task::spawn(grana_exec::Role::Compute, move |cancel, sink| {
        if cancel.cancelled() {
            return;
        }
        sink(work(&channels, cancel));
    })
}
