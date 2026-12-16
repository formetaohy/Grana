use grana_sync::Cancel;
use std::sync::Arc;

use grana_object::{ObjectIdSource, SurfaceCut, SurfaceSet};
use grana_pipeline::Event;
use grana_pipeline::replay::Work;
use grana_scene::{Job, ObjectFrame, ObjectSource};
use grana_store::SpillStore;

use crate::input::Input;
use crate::task::{Poll, Task};
use grana_pipeline::run::{self, DriftRequest, LocalizationDriftRequest, RegisterRequest};

pub struct Analysis {
    job: Job,
    input: Option<Input>,
    fallback: Option<grana_scene::SetState>,
    work: Option<Arc<Work>>,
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

    pub(crate) fn work(&self) -> Option<Arc<Work>> {
        self.work.clone()
    }

    pub(crate) fn from_work(work: Arc<Work>) -> Self {
        let job = work.job();
        let task = work_task(Arc::clone(&work));
        Self {
            job,
            input: None,
            fallback: None,
            work: Some(work),
            task,
        }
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

pub(crate) fn work_task(work: Arc<Work>) -> Task<Event> {
    Task::spawn(grana_exec::Role::Compute, move |cancel, sink| {
        let mut finished = false;
        let mut forward = |event: Event| {
            if matches!(event, Event::Done) {
                finished = true;
            }
            sink(event);
        };
        match work.run(cancel, &mut forward) {
            Ok(()) => {
                if !finished && !cancel.cancelled() {
                    sink(Event::Done);
                }
            }
            Err(fault) => sink(Event::Failed(fault)),
        }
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
            if cancel.cancelled() {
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
        if cancel.cancelled() {
            return Ok(());
        }
        sink(Event::Done);
        Ok(())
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
    work: impl FnOnce(&Cancel, &mut dyn FnMut(Event)) -> Result<(), grana_i18n::Fault> + Send + 'static,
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
        work: None,
        task,
    }
}

use grana_pipeline::Channels;
