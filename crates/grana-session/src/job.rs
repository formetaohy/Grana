use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_object::{ObjectIdSource, SurfaceCut, SurfaceSet, TrackParams};
use grana_pipeline::Channels;
use grana_scene::{Job, ObjectFrame, ObjectSource};
use grana_store::SpillStore;

use crate::input::Input;
use crate::task::{Poll, Task};
use grana_pipeline::Event;
use grana_pipeline::run::{
    self, ColocRequest, DetectRequest, DriftRequest, GrowRequest, ImportRequest, InteropRequest,
    LocalizationClusterRequest, LocalizationDriftRequest, LocalizationReportRequest,
    LocalizationRequest, RegisterRequest, SegmentRequest,
};

pub struct Analysis {
    job: Job,
    input: Option<Input>,
    fallback: Option<grana_scene::SetState>,
    task: Task<Event>,
}

impl Analysis {
    pub fn job(&self) -> Job {
        self.job
    }

    pub fn input(&self) -> Option<&Input> {
        self.input.as_ref()
    }

    pub(crate) fn update_input(&mut self, input: Option<Input>) {
        self.input = input;
    }

    pub fn keyed(self, input: Input) -> Self {
        Self {
            input: Some(input),
            ..self
        }
    }

    pub(crate) fn with_fallback(self, fallback: Option<grana_scene::SetState>) -> Self {
        Self { fallback, ..self }
    }

    pub(crate) fn take_fallback(&mut self) -> Option<grana_scene::SetState> {
        self.fallback.take()
    }

    pub fn poll(&self) -> Poll<Event> {
        match self.task.poll() {
            Poll::Event(Ok(event)) => Poll::Event(event),
            Poll::Event(Err(fault)) => Poll::Event(Event::Failed(fault.describe("the analysis"))),
            Poll::Empty => Poll::Empty,
            Poll::Closed => Poll::Closed,
        }
    }
}

pub fn detect(job: Job, channels: Arc<Channels>, request: DetectRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::detect(&channels, request, cancel, sink)
    })
}

pub fn segment(job: Job, channels: Arc<Channels>, request: SegmentRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::segment(&channels, request, cancel, sink)
    })
}

pub fn grow(job: Job, channels: Arc<Channels>, request: GrowRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::grow(&channels, request, cancel, sink)
    })
}

pub fn import(job: Job, channels: Arc<Channels>, request: ImportRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::import(&channels, request, cancel, sink)
    })
}

pub fn interop(job: Job, channels: Arc<Channels>, request: InteropRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::interop(&channels, request, cancel, sink)
    })
}

pub fn localize(job: Job, channels: Arc<Channels>, request: LocalizationRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::localization(&channels, request, cancel, sink)
    })
}

pub fn recut(
    job: Job,
    source: ObjectSource,
    cut: SurfaceCut,
    workers: usize,
    store: Arc<SpillStore>,
    ids: ObjectIdSource,
) -> Analysis {
    analyse(job, move |cancel, sink| {
        let total = source.frames() as usize;
        if total == 0 {
            sink(Event::Done);
            return Ok(());
        }
        sink(Event::Progress {
            time: 0,
            done: 0,
            total,
        });
        for time in 0..total {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let Some(frame) = source.frame(time as u32)? else {
                continue;
            };
            let ObjectFrame::Surfaces(set) = frame.as_ref() else {
                continue;
            };
            let frame = grana_analysis::recut(set, cut, workers, Some(&store))?
                .unwrap_or_else(|| SurfaceSet::empty(set.level(), set.intensities().channels()));
            sink(Event::Frame {
                time: time as u32,
                frame: ObjectFrame::Surfaces(frame).committed(&ids),
            });
            if time % 8 == 0 || time + 1 == total {
                sink(Event::Progress {
                    time: time as u32,
                    done: time + 1,
                    total,
                });
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        sink(Event::Done);
        Ok(())
    })
}

pub fn track(
    job: Job,
    frames: Vec<Vec<grana_object::TrackDetection>>,
    params: TrackParams,
    spacing: grana_volume::Spacing,
    frame_interval: f32,
) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::tracks(frames, params, spacing, frame_interval, cancel, sink);
        Ok(())
    })
}

pub fn relation(
    job: Job,
    source: ObjectSource,
    target: ObjectSource,
    shift: i32,
    same: bool,
    gate: grana_volume::Reach,
    workers: usize,
) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::relation(
            &source,
            &target,
            run::RelationRequest {
                shift,
                same,
                gate,
                workers,
            },
            cancel,
            sink,
        );
        Ok(())
    })
}

pub fn coloc(job: Job, channels: Arc<Channels>, request: ColocRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::coloc(&channels, request, cancel, sink)
    })
}

pub fn object_coloc(
    job: Job,
    channels: Arc<Channels>,
    request: grana_pipeline::run::ObjectColocRequest,
) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::object_coloc(&channels, request, cancel, sink)
    })
}

pub fn drift(job: Job, channels: Arc<Channels>, request: DriftRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::drift(&channels, request, cancel, sink)
    })
}

pub fn localization_drift(job: Job, request: LocalizationDriftRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::localization_drift(request, cancel, sink)
    })
}

pub fn localization_report(job: Job, request: LocalizationReportRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::localization_report(request, cancel, sink)
    })
}

pub fn localization_cluster(job: Job, request: LocalizationClusterRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::localization_cluster(request, cancel, sink)
    })
}

pub fn register(job: Job, channels: Arc<Channels>, request: RegisterRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::register(&channels, request, cancel, sink)
    })
}

pub fn fiducial(job: Job, request: grana_pipeline::run::FiducialRequest) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::fiducial(request, cancel, sink)
    })
}

pub fn calibration(
    job: Job,
    image: Arc<grana_image::Image>,
    settings: grana_calibration::Settings,
    iterations: u32,
) -> Analysis {
    analyse(job, move |cancel, sink| {
        run::calibrate(image, settings, iterations, cancel, sink)
    })
}

fn analyse(
    job: Job,
    work: impl FnOnce(&AtomicBool, &mut dyn FnMut(Event)) -> Result<(), grana_i18n::Fault>
    + Send
    + 'static,
) -> Analysis {
    let task = Task::spawn(grana_exec::Role::Compute, move |cancel, sink| {
        if let Err(detail) = work(cancel, sink) {
            sink(Event::Failed(detail));
        }
    });
    Analysis {
        job,
        input: None,
        fallback: None,
        task,
    }
}
