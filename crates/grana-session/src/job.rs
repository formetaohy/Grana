use std::sync::Arc;

use grana_pipeline::Event;
use grana_pipeline::replay::Work;
use grana_scene::{Job, SetState};

use crate::input::Input;
use crate::task::{Poll, Task};

pub struct Analysis {
    job: Job,
    input: Option<Input>,
    fallback: Option<SetState>,
    work: Arc<Work>,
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

    pub(crate) fn with_fallback(self, fallback: Option<SetState>) -> Self {
        Self { fallback, ..self }
    }

    pub(crate) fn take_fallback(&mut self) -> Option<SetState> {
        self.fallback.take()
    }

    pub(crate) fn work(&self) -> Arc<Work> {
        Arc::clone(&self.work)
    }

    pub(crate) fn from_work(work: Arc<Work>) -> Self {
        let job = work.job();
        let task = work_task(Arc::clone(&work));
        Self {
            job,
            input: None,
            fallback: None,
            work,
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
