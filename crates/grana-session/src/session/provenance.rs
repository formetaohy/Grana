use grana_i18n::task::Label;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use grana_interop::Crate;
use grana_scene::{TableRequest, Trace};

use super::*;

use crate::task::Progress;

pub(super) struct Export {
    task: Progress<Result<PathBuf, Fault>>,
}

pub(super) struct Request {
    pub root: PathBuf,
    pub name: String,
    pub fingerprint: Option<Fingerprint>,
    pub source: Option<PathBuf>,
    pub protocol: Protocol,
    pub sets: Vec<Set>,
}

pub(super) struct Set {
    pub key: String,
    pub label: String,
    pub trace: Trace,
    pub table: TableRequest,
}

impl Export {
    pub(crate) fn start(request: Request) -> Self {
        let task = Progress::spawn(grana_exec::Role::Write, move |cancel, progress| {
            write(request, cancel, progress)
        });
        Self { task }
    }

    pub(crate) fn label(&self) -> Label {
        Label::Provenance
    }

    pub(crate) fn progress(&self) -> (usize, usize) {
        self.task.progress()
    }

    pub(crate) fn stepped(&mut self) -> bool {
        self.task.stepped()
    }

    pub(crate) fn poll(&mut self) -> Poll<Result<PathBuf, Fault>> {
        let outcome = crate::task::folded(self.task.poll(), "the provenance export");
        match &outcome {
            Poll::Event(Ok(path)) => {
                grana_log::info!(target: "grana::session", path = %path.display(), "the provenance crate was written");
            }
            Poll::Event(Err(detail)) => {
                grana_log::error!(target: "grana::session", %detail, "the provenance crate failed");
            }
            Poll::Empty | Poll::Closed => {}
        }
        outcome
    }
}

fn write(
    request: Request,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<PathBuf, Fault> {
    let Request {
        root,
        name,
        fingerprint,
        source,
        protocol,
        sets,
    } = request;
    let stopped = || cancel.load(Ordering::Relaxed);
    let protocol_path = root.join(grana_protocol::Protocol::FILE);
    protocol
        .write(&protocol_path)
        .map_err(|error| Fault::external(error.to_string()))?;
    let mut record = Crate::new(
        &name,
        "The analysis of a microscopy dataset",
        "Grana",
        env!("CARGO_PKG_VERSION"),
    );
    if let Some(fingerprint) = fingerprint {
        record.fingerprint(&fingerprint.hex(), grana_image::FINGERPRINT_COVERAGE);
    }
    if let Some(path) = source.as_deref() {
        record.source(path);
    }
    record.part(
        grana_protocol::Protocol::FILE,
        grana_protocol::Protocol::FILE,
        grana_protocol::Protocol::MEDIA_TYPE,
        "the protocol that reproduces the analysis",
    );
    let total = sets.len();
    for (done, set) in sets.into_iter().enumerate() {
        if stopped() {
            return Err(Fault::Cancelled);
        }
        progress(done, total);
        let Set {
            key,
            label,
            trace,
            table,
        } = set;
        let table = table.build();
        let file = format!("measurements/{key}-objects.csv");
        let path = root.join(&file);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| Fault::Create {
                path: folder.display().to_string(),
                detail: error.to_string(),
            })?;
        }
        super::export::write_whole(&path, &table)?;
        record.part(
            &file,
            &format!("{key}-objects.csv"),
            "text/csv",
            &format!("the objects of {label} at every frame"),
        );
        record.action(
            &format!("#create-{key}"),
            &format!("{} of {label}", trace.algorithm().title()),
            &format!(
                "{} v{} over {} objects",
                trace.algorithm().title(),
                trace.version(),
                trace.objects()
            ),
            &[file, grana_protocol::Protocol::FILE.to_string()],
        );
    }
    progress(total, total);
    record
        .write(&root)
        .map_err(|error| Fault::external(error.to_string()))
}
