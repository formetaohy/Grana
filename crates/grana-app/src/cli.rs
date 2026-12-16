use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};

use grana_i18n::Language;
use grana_i18n::console;
use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
use grana_protocol::Protocol;
use grana_session::Access;

use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::{App, Snapshot};
use crate::capture::OfflineCapture;
use crate::render::Request;

pub(crate) fn language() -> Language {
    Language::from_environment().unwrap_or_else(Language::system)
}

pub(crate) fn configure_budget() -> Result<(), String> {
    static STATE: OnceLock<Result<(), String>> = OnceLock::new();
    STATE
        .get_or_init(|| match grana_gpu::physical_memory() {
            Some(bytes) => {
                grana_store::Budget::shared().set_total(bytes);
                grana_log::info!(
                    target: "grana::cache",
                    total = bytes,
                    "the cache ledger reports its total"
                );
                Ok(())
            }
            None => Err(
                "the system reports no physical memory; grana cannot size its cache ledger"
                    .to_string(),
            ),
        })
        .clone()
}

pub(crate) fn update_assist(setup: &Path, wait: u32, launch: &Path) -> ExitCode {
    match grana_update::assist(setup, wait, launch) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            grana_log::error!(target: "grana::update", %error, "the updater agent stopped");
            grana_log::alert!("{}", console::update_failed(language(), &error.to_string()));
            ExitCode::FAILURE
        }
    }
}

fn prepare_capture(capture: Option<&Path>) -> Result<(), String> {
    let Some(path) = capture else {
        return Ok(());
    };
    let png = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
    if !png {
        return Err(console::capture_needs_png(
            language(),
            &path.display().to_string(),
        ));
    }
    let Some(directory) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    std::fs::create_dir_all(directory).map_err(|error| {
        console::folder_failed(
            language(),
            &directory.display().to_string(),
            &error.to_string(),
        )
    })
}

pub(crate) fn open(capture: Option<Snapshot>, startup: Option<String>, access: Access) -> ExitCode {
    if let Err(detail) = prepare_capture(capture.as_ref().map(Snapshot::path)) {
        grana_log::error!(target: "grana::app", "{detail}");
        grana_log::alert!("{detail}");
        return ExitCode::FAILURE;
    }
    grana_log::info!(
        target: "grana::app",
        viewer = !access.author(),
        ?capture,
        ?startup,
        "opening the application"
    );
    let event_loop = EventLoop::<crate::app::Wake>::with_user_event()
        .build()
        .expect("failed to create the event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new(capture, startup, access, event_loop.create_proxy());
    event_loop
        .run_app(&mut app)
        .expect("the event loop terminated abnormally");
    if app.failed().is_some() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub(crate) fn clear_cache() -> ExitCode {
    let cleared = grana_image::clear_cache().and_then(|pyramid| {
        grana_pipeline::surface::clear_cache().map(|surface| pyramid + surface)
    });
    match cleared {
        Ok(bytes) => {
            grana_log::info!(target: "grana::cache", bytes, "cleared the derived cache");
            grana_log::out!(
                "{}",
                console::cleared(language(), bytes as f64 / (1024.0 * 1024.0))
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            grana_log::error!(target: "grana::cache", %error, "failed to clear the derived cache");
            grana_log::alert!("{}", console::clear_failed(language(), &error.to_string()));
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn batch(
    protocol: &Path,
    datasets: &Path,
    output: &Path,
    jobs: Option<usize>,
    project: bool,
    channels: bool,
) -> ExitCode {
    let protocol = match Protocol::read(protocol) {
        Ok(protocol) => protocol,
        Err(error) => {
            grana_log::error!(target: "grana::batch", %error, "failed to read the protocol");
            grana_log::alert!(
                "{}",
                console::protocol_unreadable(
                    language(),
                    &protocol.display().to_string(),
                    &error.to_string()
                )
            );
            return ExitCode::FAILURE;
        }
    };
    let datasets = match discover(datasets, protocol.stitch()) {
        Ok(found) if found.is_empty() => {
            grana_log::error!(target: "grana::batch", "the dataset folder is empty");
            grana_log::alert!(
                "{}",
                console::no_dataset(language(), &datasets.display().to_string())
            );
            return ExitCode::FAILURE;
        }
        Ok(found) => found,
        Err(error) => {
            grana_log::error!(target: "grana::batch", %error, "failed to discover the datasets");
            grana_log::alert!(
                "{}",
                console::scan_failed(
                    language(),
                    &datasets.display().to_string(),
                    &error.to_string()
                )
            );
            return ExitCode::FAILURE;
        }
    };
    let running = Batch::start(Plan {
        protocol,
        datasets,
        output: output.to_path_buf(),
        jobs: jobs.unwrap_or_else(grana_pipeline::default_jobs),
        project,
        channels,
        capture: Some(Arc::new(OfflineCapture::new())),
    });
    let language = language();
    let control = running.control();
    let listener = crate::listener::Listener::start();
    grana_log::out!("{}", console::batch_prompt(language));
    let mut failures = 0;
    let mut heard = true;
    let outcome = 'run: loop {
        let mut progressed = false;
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => {
                progressed = true;
                match event {
                    BatchEvent::Started { name, .. } => grana_log::out!("{name}"),
                    BatchEvent::Step { label, .. } => {
                        grana_log::out!("{}", console::step(language, &label.text(language)));
                    }
                    BatchEvent::Progress { .. } => {}
                    BatchEvent::Dataset { outcome, .. } => match outcome {
                        Outcome::Complete {
                            objects,
                            detail,
                            resumed,
                        } => {
                            let line = match resumed {
                                true => console::dataset_done_resumed(language, objects, &detail),
                                false => console::dataset_done(language, objects, &detail),
                            };
                            grana_log::out!("{line}");
                        }
                        Outcome::Failed { detail } => {
                            grana_log::alert!(
                                "{}",
                                console::dataset_failed(language, &detail.text(language))
                            );
                            failures += 1;
                        }
                    },
                    BatchEvent::Failed(detail) => {
                        grana_log::alert!(
                            "{}",
                            console::batch_failed(language, &detail.text(language))
                        );
                        failures += 1;
                    }
                    BatchEvent::Comparison(report) => {
                        for row in &report.groups {
                            grana_log::out!("  {}", grana_session::comparison_row(language, row));
                        }
                        for test in report.tests.iter().filter(|test| test.significant()) {
                            grana_log::out!(
                                "  {}",
                                grana_session::significance_test(language, &test.group_a, test)
                            );
                        }
                    }
                    BatchEvent::Done { cancelled } => {
                        if cancelled {
                            grana_log::alert!("{}", console::batch_cancelled(language));
                            failures += 1;
                        }
                        break 'run if failures == 0 {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::FAILURE
                        };
                    }
                }
            }
            grana_pipeline::BatchPoll::Empty => {}
            grana_pipeline::BatchPoll::Closed => {
                grana_log::error!(target: "grana::batch", "the batch stopped before it finished");
                grana_log::alert!("{}", console::batch_stopped(language));
                break 'run ExitCode::FAILURE;
            }
        }
        if heard {
            match listener.poll() {
                grana_exec::Poll::Event(crate::listener::Heard::Line(line)) => {
                    progressed = true;
                    match line.trim().to_ascii_lowercase().as_str() {
                        "p" if control.paused() => {
                            control.resume();
                            grana_log::out!("{}", console::batch_resumed(language));
                        }
                        "p" => {
                            control.pause();
                            grana_log::out!("{}", console::batch_paused(language));
                        }
                        "c" => {
                            control.cancel();
                            grana_log::out!("{}", console::batch_cancelling(language));
                            heard = false;
                        }
                        "" => {}
                        _ => grana_log::out!("{}", console::batch_prompt(language)),
                    }
                }
                grana_exec::Poll::Event(crate::listener::Heard::Closed) => {
                    heard = false;
                    grana_log::alert!("{}", console::batch_input_closed(language));
                }
                grana_exec::Poll::Event(crate::listener::Heard::Failed(detail)) => {
                    heard = false;
                    grana_log::error!(target: "grana::batch", %detail, "the batch console stopped reading commands");
                    grana_log::alert!("{}", console::batch_input_failed(language, &detail));
                }
                grana_exec::Poll::Empty => {}
                grana_exec::Poll::Closed => {
                    heard = false;
                    grana_log::alert!("{}", console::batch_input_closed(language));
                }
            }
        }
        if !progressed {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    listener.finish();
    outcome
}

pub(crate) fn session(input: &Path, script: &Path) -> ExitCode {
    match crate::driver::run(input, script) {
        Ok(path) => {
            grana_log::info!(target: "grana::session", report = %path.display(), "the session finished");
            grana_log::out!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(detail) => {
            grana_log::error!(target: "grana::session", %detail, "the session failed");
            grana_log::alert!("{}", console::render_failed(language(), &detail));
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn render(request: Request) -> ExitCode {
    match crate::render::run(&request) {
        Ok(path) => {
            grana_log::info!(target: "grana::render", output = %path.display(), "the render finished");
            grana_log::out!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(fault) => {
            grana_log::error!(target: "grana::render", detail = %fault, "the render failed");
            grana_log::alert!(
                "{}",
                console::render_failed(language(), &fault.text(language()))
            );
            ExitCode::FAILURE
        }
    }
}
