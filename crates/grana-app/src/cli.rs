use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Once};

use grana_pipeline::{Batch, BatchEvent, Control, Outcome, Plan, discover};
use grana_protocol::Protocol;
use grana_session::Access;
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::{App, Snapshot};
use crate::capture::OfflineCapture;
use crate::render::Request;

pub(crate) fn configure_budget() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let bytes = grana_gpu::physical_memory().expect("the system reports its physical memory");
        grana_store::Budget::shared().set_total(bytes);
        grana_log::info!(
            target: "grana::cache",
            total = bytes,
            "the cache ledger reports its total"
        );
    });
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
            eprintln!("{error}");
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
        return Err(format!(
            "a capture writes a PNG image, so {} needs a .png name",
            path.display()
        ));
    }
    let Some(directory) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    std::fs::create_dir_all(directory).map_err(|error| {
        format!(
            "failed to create the folder {}: {error}",
            directory.display()
        )
    })
}

fn open(capture: Option<Snapshot>, startup: Option<String>, access: Access) -> ExitCode {
    configure_budget();
    if let Err(detail) = prepare_capture(capture.as_ref().map(Snapshot::path)) {
        grana_log::error!(target: "grana::app", "{detail}");
        eprintln!("{detail}");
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
            println!(
                "cleared {:.1} MiB of derived data",
                bytes as f64 / (1024.0 * 1024.0)
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            grana_log::error!(target: "grana::cache", %error, "failed to clear the derived cache");
            eprintln!("failed to clear the derived cache: {error}");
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
    configure_budget();
    let protocol = match Protocol::read(protocol) {
        Ok(protocol) => protocol,
        Err(error) => {
            grana_log::error!(target: "grana::batch", %error, "failed to read the protocol");
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let datasets = match discover(datasets, protocol.stitch().is_some()) {
        Ok(found) if found.is_empty() => {
            grana_log::error!(target: "grana::batch", "the dataset folder is empty");
            eprintln!("{} holds no dataset", datasets.display());
            return ExitCode::FAILURE;
        }
        Ok(found) => found,
        Err(error) => {
            grana_log::error!(target: "grana::batch", %error, "failed to discover the datasets");
            eprintln!("{error}");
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
    listen(running.control());
    let mut failures = 0;
    while let Some(event) = running.wait() {
        match event {
            BatchEvent::Started { name, .. } => println!("{name}"),
            BatchEvent::Step { label, .. } => println!("  {label}"),
            BatchEvent::Progress { .. } => {}
            BatchEvent::Dataset { outcome, .. } => match outcome {
                Outcome::Complete {
                    objects,
                    detail,
                    resumed,
                } => {
                    if resumed {
                        println!("  {objects} objects · {detail} (resumed)");
                    } else {
                        println!("  {objects} objects · {detail}");
                    }
                }
                Outcome::Failed { detail } => {
                    eprintln!("  failed: {detail}");
                    failures += 1;
                }
            },
            BatchEvent::Failed(detail) => {
                eprintln!("{detail}");
                failures += 1;
            }
            BatchEvent::Comparison(report) => {
                for row in &report.groups {
                    println!(
                        "  {} · {} ({}) over {} objects in {} images",
                        row.group, row.name, row.kind, row.objects, row.images
                    );
                }
                for test in report.tests.iter().filter(|test| test.significant()) {
                    println!(
                        "  {} vs {} · {} · {} on {}: {} samples in {} images per group, Welch p={} q={} · image rank p={} q={} g={} Δ={:.2} {}",
                        test.group_a,
                        test.group_b,
                        test.name,
                        test.metric.name(),
                        test.level().key(),
                        test.test.samples_a(),
                        test.test.clusters_a(),
                        test.p_text(),
                        test.q_text(),
                        test.rank_p_text(),
                        test.rank_q_text(),
                        test.effect
                            .map_or_else(|| "-".to_string(), |effect| format!("{effect:.2}")),
                        test.rank.delta(),
                        test.mark()
                    );
                }
            }
            BatchEvent::Done { cancelled } => {
                if cancelled {
                    eprintln!("the batch was cancelled");
                    failures += 1;
                }
                return if failures == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
        }
    }
    grana_log::error!(target: "grana::batch", "the batch stopped before it finished");
    eprintln!("the batch stopped before it finished");
    ExitCode::FAILURE
}

pub fn render(arguments: &[String]) -> Option<ExitCode> {
    configure_budget();
    let mut paths = Vec::new();
    let mut width = None;
    let mut height = None;
    let mut time = None;
    let mut view = None;
    let mut lineage = None;
    let mut transparent = false;
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--width" => {
                width = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--height" => {
                height = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--time" => {
                time = Some(arguments.get(index + 1)?.parse().ok()?);
                index += 2;
            }
            "--view" => {
                view = Some(arguments.get(index + 1)?.clone());
                index += 2;
            }
            "--lineage" => {
                lineage = Some(arguments.get(index + 1)?.clone());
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
    let request = Request {
        input: input.clone(),
        output: output.clone(),
        width,
        height,
        time,
        view,
        lineage,
        transparent,
    };
    match crate::render::run(&request) {
        Ok(path) => {
            grana_log::info!(target: "grana::render", output = %path.display(), "the render finished");
            println!("{}", path.display());
            Some(ExitCode::SUCCESS)
        }
        Err(detail) => {
            grana_log::error!(target: "grana::render", %detail, "the render failed");
            eprintln!("{detail}");
            Some(ExitCode::FAILURE)
        }
    }
}

fn listen(control: Control) {
    println!("press p to pause or resume the batch, c to cancel it");
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut line = String::new();
        loop {
            line.clear();
            match stdin.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            match line.trim().to_ascii_lowercase().as_str() {
                "p" if control.paused() => {
                    control.resume();
                    println!("the batch resumed");
                }
                "p" => {
                    control.pause();
                    println!("the batch paused");
                }
                "c" => {
                    control.cancel();
                    println!("the batch is cancelling");
                    return;
                }
                "" => {}
                _ => println!("press p to pause or resume the batch, c to cancel it"),
            }
        }
    });
}
