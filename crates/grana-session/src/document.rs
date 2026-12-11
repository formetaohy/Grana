use std::path::{Path, PathBuf};
use std::sync::Arc;

use grana_exec::Role;
use grana_i18n::task::Label;
use grana_project::{Error, Project};
use grana_store::SpillStore;

use crate::task::{Poll, Progress};

pub(crate) enum Outcome {
    Saved,
    Opened(Box<Project>),
    Failed(grana_i18n::Fault),
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Document,
    Field(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Save,
    Open,
}

pub(crate) struct Document {
    task: Progress<Outcome>,
    path: PathBuf,
    hash: Option<u64>,
    target: Target,
    label: Label,
}

impl Document {
    pub(crate) fn save(project: Project, path: PathBuf, hash: Option<u64>) -> Self {
        Self::save_as(project, path, hash, Target::Document)
    }

    pub(crate) fn save_field(
        project: Project,
        path: PathBuf,
        hash: Option<u64>,
        series: usize,
    ) -> Self {
        Self::save_as(project, path, hash, Target::Field(series))
    }

    fn save_as(project: Project, path: PathBuf, hash: Option<u64>, target: Target) -> Self {
        let headline = label(Direction::Save, &path);
        let destination = path.clone();
        let task = Progress::spawn(Role::Write, move |cancel, progress| {
            saved(project.write(&destination, cancel, progress))
        });
        Self {
            task,
            path,
            hash,
            target,
            label: headline,
        }
    }

    pub(crate) fn open(path: PathBuf, store: Arc<SpillStore>) -> Self {
        let headline = label(Direction::Open, &path);
        let target = path.clone();
        let task = Progress::spawn(Role::Read, move |cancel, progress| {
            opened(Project::read(&target, store, cancel, progress))
        });
        Self {
            task,
            path,
            hash: None,
            target: Target::Document,
            label: headline,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn hash(&self) -> Option<u64> {
        self.hash
    }

    pub(crate) fn target(&self) -> Target {
        self.target
    }

    pub(crate) fn label(&self) -> Label {
        self.label.clone()
    }

    pub(crate) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(crate) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(crate) fn poll(&mut self) -> Poll<Outcome> {
        match self.task.poll() {
            Poll::Event(Ok(outcome)) => Poll::Event(outcome),
            Poll::Event(Err(fault)) => {
                Poll::Event(Outcome::Failed(fault.describe("the project transfer")))
            }
            Poll::Empty => Poll::Empty,
            Poll::Closed => Poll::Closed,
        }
    }
}

fn label(direction: Direction, path: &Path) -> Label {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project")
        .to_string();
    match direction {
        Direction::Save => Label::Saving(name),
        Direction::Open => Label::Opening(name),
    }
}

fn saved(outcome: Result<(), Error>) -> Outcome {
    match outcome {
        Ok(()) => Outcome::Saved,
        Err(Error::Cancelled) => Outcome::Cancelled,
        Err(error) => Outcome::Failed(project_fault(error)),
    }
}

fn opened(outcome: Result<Project, Error>) -> Outcome {
    match outcome {
        Ok(project) => Outcome::Opened(Box::new(project)),
        Err(Error::Cancelled) => Outcome::Cancelled,
        Err(error) => Outcome::Failed(project_fault(error)),
    }
}

fn project_fault(error: Error) -> grana_i18n::Fault {
    match error {
        Error::Cancelled => grana_i18n::Fault::Cancelled,
        Error::Write { path, detail } => grana_i18n::Fault::Write {
            path: path.display().to_string(),
            detail,
        },
        Error::Read { path, detail } => grana_i18n::Fault::Read {
            path: path.display().to_string(),
            detail,
        },
        Error::Format { path, detail } => grana_i18n::Fault::ProjectFormat {
            path: path.display().to_string(),
            detail,
        },
    }
}
