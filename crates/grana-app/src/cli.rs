use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, OnceLock};

use grana_i18n::Language;
use grana_i18n::console;
use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
use grana_protocol::Protocol;
use grana_session::Access;
use grana_volume::Projection;
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::{App, Snapshot};
use crate::capture::OfflineCapture;
use crate::render::Request;

pub(crate) fn language() -> Language {
    Language::from_environment().unwrap_or_else(Language::system)
}

pub fn projection(value: &str) -> Option<Projection> {
    match value {
        "maximum" => Some(Projection::Maximum),
        "blend" => Some(Projection::Blend),
        "shading" => Some(Projection::Shading),
        _ => None,
    }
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

pub fn gui(capture: Option<Snapshot>, startup: Option<String>) -> ExitCode {
    open(capture, startup, Access::Author)
}

pub fn viewer(capture: Option<Snapshot>, startup: Option<String>) -> ExitCode {
    open(capture, startup, Access::Viewer)
}

pub fn update_assist(arguments: &[String]) -> ExitCode {
    match grana_update::assist(arguments) {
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

fn open(capture: Option<Snapshot>, startup: Option<String>, access: Access) -> ExitCode {
    if let Err(detail) = configure_budget() {
        grana_log::error!(target: "grana::app", "{detail}");
        grana_log::alert!("{detail}");
        return ExitCode::FAILURE;
    }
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

pub fn clear_cache() -> ExitCode {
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

pub fn batch(
    protocol: &Path,
    datasets: &Path,
    output: &Path,
    jobs: Option<usize>,
    project: bool,
    channels: bool,
) -> ExitCode {
    if let Err(detail) = configure_budget() {
        grana_log::error!(target: "grana::batch", "{detail}");
        grana_log::alert!("{detail}");
        return ExitCode::FAILURE;
    }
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
        clock: grana_pipeline::Clock::default(),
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

pub fn session_command(arguments: &[String]) -> Option<ExitCode> {
    let mut paths = Vec::new();
    for argument in arguments {
        if argument.starts_with("--") {
            return None;
        }
        paths.push(PathBuf::from(argument));
    }
    let [input, script] = paths.as_slice() else {
        return None;
    };
    if let Err(detail) = configure_budget() {
        grana_log::error!(target: "grana::session", "{detail}");
        grana_log::alert!("{detail}");
        return Some(ExitCode::FAILURE);
    }
    match crate::driver::run(input, script) {
        Ok(path) => {
            grana_log::info!(target: "grana::session", report = %path.display(), "the session finished");
            grana_log::out!("{}", path.display());
            Some(ExitCode::SUCCESS)
        }
        Err(detail) => {
            grana_log::error!(target: "grana::session", %detail, "the session failed");
            grana_log::alert!("{}", console::render_failed(language(), &detail));
            Some(ExitCode::FAILURE)
        }
    }
}

pub fn render(arguments: &[String]) -> Option<ExitCode> {
    let mut paths = Vec::new();
    let mut width = None;
    let mut height = None;
    let mut time = None;
    let mut view = None;
    let mut lineage = None;
    let mut transparent = false;
    let mut projection = None;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--width" => {
                if width.is_some() {
                    return None;
                }
                width = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--height" => {
                if height.is_some() {
                    return None;
                }
                height = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--time" => {
                if time.is_some() {
                    return None;
                }
                time = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--view" => {
                if view.is_some() {
                    return None;
                }
                view = Some(arguments.get(index + 1)?.clone());
                index += 2;
            }
            "--lineage" => {
                if lineage.is_some() {
                    return None;
                }
                lineage = Some(arguments.get(index + 1)?.clone());
                index += 2;
            }
            "--projection" => {
                if projection.is_some() {
                    return None;
                }
                projection = Some(self::projection(arguments.get(index + 1)?)?);
                index += 2;
            }
            "--transparent" => {
                transparent = true;
                index += 1;
            }
            option if option.starts_with("--") => return None,
            value => {
                paths.push(PathBuf::from(value));
                index += 1;
            }
        }
    }
    let [input, output] = paths.as_slice() else {
        return None;
    };
    if let Err(detail) = configure_budget() {
        grana_log::error!(target: "grana::render", "{detail}");
        grana_log::alert!("{detail}");
        return Some(ExitCode::FAILURE);
    }
    let request = Request {
        input: input.clone(),
        output: output.clone(),
        width,
        height,
        time,
        view,
        lineage,
        transparent,
        projection,
    };
    match crate::render::run(&request) {
        Ok(path) => {
            grana_log::info!(target: "grana::render", output = %path.display(), "the render finished");
            grana_log::out!("{}", path.display());
            Some(ExitCode::SUCCESS)
        }
        Err(fault) => {
            grana_log::error!(target: "grana::render", detail = %fault, "the render failed");
            grana_log::alert!(
                "{}",
                console::render_failed(language(), &fault.text(language()))
            );
            Some(ExitCode::FAILURE)
        }
    }
}
