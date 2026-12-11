use grana_i18n::task::Label;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use grana_mesh::Format as MeshFormat;
use grana_pipeline::mesh::{Export, Job};
use grana_scene::ObjectSetId;

use crate::task::{Poll, Progress};

#[derive(Debug)]
pub(super) enum Outcome {
    Written(PathBuf),
    Empty,
    Failed(grana_i18n::Fault),
}

pub(super) struct Meshes {
    format: MeshFormat,
    task: Progress<Vec<(ObjectSetId, Outcome)>>,
    sets: Vec<ObjectSetId>,
}

impl Meshes {
    pub(super) fn start(format: MeshFormat, jobs: Vec<Job>) -> Self {
        let sets = jobs.iter().map(Job::set).collect::<Vec<ObjectSetId>>();
        let total = jobs.len();
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            let mut outcomes = Vec::with_capacity(total);
            for (index, job) in jobs.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let set = job.set();
                let target = job.target().to_path_buf();
                progress(index, total);
                let outcome = match job.write(cancel) {
                    Ok(Export::Written) => Outcome::Written(target),
                    Ok(Export::Empty) => Outcome::Empty,
                    Err(fault) => Outcome::Failed(fault),
                };
                outcomes.push((set, outcome));
            }
            progress(total, total);
            outcomes
        });
        Self { format, task, sets }
    }

    pub(super) fn format(&self) -> MeshFormat {
        self.format
    }

    pub(super) fn label(&self) -> Label {
        Label::Meshes
    }

    pub(super) fn sets(&self) -> &[ObjectSetId] {
        &self.sets
    }

    pub(super) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(super) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(super) fn poll(&mut self) -> Poll<Vec<(ObjectSetId, Outcome)>> {
        match self.task.poll() {
            Poll::Event(Ok(outcomes)) => Poll::Event(outcomes),
            Poll::Event(Err(fault)) => Poll::Event(
                self.sets
                    .iter()
                    .map(|set| (*set, Outcome::Failed(fault.describe("the mesh export"))))
                    .collect(),
            ),
            Poll::Empty => Poll::Empty,
            Poll::Closed => Poll::Closed,
        }
    }
}
