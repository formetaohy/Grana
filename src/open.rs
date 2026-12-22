use std::path::{Path, PathBuf};

use crate::app::workspace::Workspace;
use grana_base::fault::Fault;
use grana_base::sync::Cancel;
use grana_image::{Selection, Source};
use grana_project::ViewState;

pub(crate) fn open_selected(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &Selection,
) -> Result<Workspace, Fault> {
    open(input, series, group, selection.clone(), None)
}

pub(crate) fn open_cancelled(
    input: &str,
    series: usize,
    cancel: &Cancel,
) -> Result<Workspace, Fault> {
    open(input, series, None, Selection::new(), Some(cancel))
}

pub(crate) fn open_cancelled_selected(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: &Selection,
    cancel: &Cancel,
) -> Result<Workspace, Fault> {
    open(input, series, group, selection.clone(), Some(cancel))
}

fn open(
    input: &str,
    series: usize,
    group: Option<&str>,
    selection: Selection,
    cancel: Option<&Cancel>,
) -> Result<Workspace, Fault> {
    let fallback = Cancel::new();
    let cancel = cancel.unwrap_or(&fallback);
    if cancel.cancelled() {
        return Err(Fault::Cancelled);
    }
    let selected = group.is_some() || !selection.is_empty();
    if grana_image::is_remote(input) {
        return Workspace::open_source(
            Source::remote_series(input.to_string(), series)
                .with_group(group.map(str::to_string))
                .with_selection(selection),
            cancel,
        );
    }
    let path = PathBuf::from(input);
    if !path.exists() {
        return Err(Fault::InputMissing {
            path: input.to_string(),
        });
    }
    if (series > 0 || selected) && grana_image::is_image(&path) {
        return Workspace::open_source(
            Source::file_series(path, series)
                .with_group(group.map(str::to_string))
                .with_selection(selection),
            cancel,
        );
    }
    Workspace::open_path(&path, cancel)
}

pub(crate) fn await_identity_cancelled(
    workspace: &mut Workspace,
    _input: &str,
    cancel: &Cancel,
) -> Result<(), Fault> {
    if cancel.cancelled() {
        return Err(Fault::Cancelled);
    }
    workspace.ensure_identity()
}

pub(crate) fn save_project_cancelled(
    workspace: &mut Workspace,
    path: &Path,
    view: ViewState,
    cancel: &Cancel,
) -> Result<(), Fault> {
    if cancel.cancelled() {
        return Err(Fault::Cancelled);
    }
    workspace.save_project(path, view, cancel)
}
