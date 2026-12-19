use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grana_i18n::Fault;
use grana_project::ViewState;
use grana_session::{Kind, Session, Transfer};
use grana_sync::Cancel;

const OPEN_LIMIT: Duration = Duration::from_secs(600);
const OPEN_POLL: Duration = Duration::from_millis(10);

fn language() -> grana_i18n::Language {
    grana_i18n::Language::English
}

fn failure(session: &Session, input: &str) -> Fault {
    match session.message() {
        Some(message) => Fault::external(message.text(language())),
        None => Fault::CouldNotOpen {
            path: input.to_string(),
        },
    }
}

fn cancelled(cancel: Option<&Cancel>) -> bool {
    cancel.is_some_and(Cancel::cancelled)
}

pub(crate) fn session(input: &str, series: usize) -> Result<Session, Fault> {
    open(input, series, None)
}

pub(crate) fn session_cancelled(
    input: &str,
    series: usize,
    cancel: &Cancel,
) -> Result<Session, Fault> {
    open(input, series, Some(cancel))
}

fn open(input: &str, series: usize, cancel: Option<&Cancel>) -> Result<Session, Fault> {
    let mut session = Session::new();
    let transfer = if grana_image::is_remote(input) {
        session.begin_remote_series(input.to_string(), series)
    } else {
        let path = PathBuf::from(input);
        if !path.exists() {
            return Err(Fault::InputMissing {
                path: input.to_string(),
            });
        }
        if series > 0 && grana_image::is_image(&path) {
            session.begin_load_series(path, series)
        } else {
            session.open_path(path)
        }
    };
    if !matches!(transfer, Transfer::Started) {
        return Err(failure(&session, input));
    }
    let start = Instant::now();
    loop {
        if cancelled(cancel) {
            return Err(Fault::Cancelled);
        }
        session.poll();
        if session.scene().is_some() {
            return Ok(session);
        }
        if let Some(message) = session.message()
            && message.kind() == Kind::Error
        {
            return Err(Fault::external(message.text(language())));
        }
        if start.elapsed() >= OPEN_LIMIT {
            return Err(Fault::OpenTimeout {
                path: input.to_string(),
                seconds: OPEN_LIMIT.as_secs(),
            });
        }
        std::thread::sleep(OPEN_POLL);
    }
}

pub(crate) fn await_identity_cancelled(
    session: &mut Session,
    input: &str,
    cancel: &Cancel,
) -> Result<(), Fault> {
    let start = Instant::now();
    loop {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        session.poll();
        if let Some(message) = session.message()
            && message.kind() == Kind::Error
        {
            return Err(Fault::external(message.text(language())));
        }
        if session.fingerprinted()
            && !session.running()
            && session.loading().is_none()
            && !session.transferring()
        {
            return Ok(());
        }
        if start.elapsed() >= OPEN_LIMIT {
            return Err(Fault::external(format!(
                "the dataset {input} did not finish fingerprinting within {} seconds",
                OPEN_LIMIT.as_secs()
            )));
        }
        std::thread::sleep(OPEN_POLL);
    }
}

pub(crate) fn save_project_cancelled(
    session: &mut Session,
    path: &Path,
    view: ViewState,
    cancel: &Cancel,
) -> Result<(), Fault> {
    session.save_project(path.to_path_buf(), view);
    let start = Instant::now();
    loop {
        if cancel.cancelled() {
            return Err(Fault::Cancelled);
        }
        session.poll();
        if let Some(message) = session.message()
            && message.kind() == Kind::Error
        {
            return Err(Fault::external(message.text(language())));
        }
        if !session.engaged() {
            return if session.project() == Some(path) {
                Ok(())
            } else {
                Err(Fault::external(format!(
                    "the project {} was not saved",
                    path.display()
                )))
            };
        }
        if start.elapsed() >= OPEN_LIMIT {
            return Err(Fault::external(format!(
                "the project {} did not finish saving within {} seconds",
                path.display(),
                OPEN_LIMIT.as_secs()
            )));
        }
        std::thread::sleep(OPEN_POLL);
    }
}
