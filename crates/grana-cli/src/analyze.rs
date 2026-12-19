use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use grana_pipeline::{Batch, BatchEvent, Control, Outcome, Plan, discover};
use grana_protocol::Protocol;

use crate::Error;
use crate::command::AnalyzeArgs;

fn push(output: &mut String, streaming: bool, line: String) {
    if streaming {
        print!("{line}");
        let _ = std::io::stdout().flush();
    } else {
        output.push_str(&line);
    }
}

pub(crate) fn run(arguments: AnalyzeArgs) -> Result<String, Error> {
    if arguments.jobs == Some(0) {
        return Err(Error::invalid("--jobs must be a positive whole number"));
    }
    let protocol = Protocol::read(&arguments.protocol)?;
    let datasets = discover(&arguments.datasets, protocol.stitch()).map_err(|error| {
        Error::failed(format!(
            "failed to read the datasets in {}: {error}",
            arguments.datasets.display()
        ))
    })?;
    if datasets.is_empty() {
        return Err(Error::invalid(format!(
            "{} holds no dataset",
            arguments.datasets.display()
        )));
    }
    let dataset_count = datasets.len();
    let running = Batch::start(Plan {
        protocol,
        datasets,
        output: arguments.output.clone(),
        jobs: arguments.jobs.unwrap_or_else(grana_pipeline::default_jobs),
        project: arguments.project,
        channels: arguments.channels,
        capture: Some(Arc::new(crate::capture::OfflineCapture::new())),
        clock: grana_pipeline::Clock::default(),
    });
    let control = running.control();
    let controls = start_control_reader(arguments.control);
    let streaming = arguments.events || arguments.control;
    let language = grana_i18n::Language::English;
    let mut names = Vec::new();
    let mut output = String::new();
    let mut failures = 0usize;
    loop {
        drain_controls(&controls, &control, dataset_count, &mut output, streaming);
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => match event {
                BatchEvent::Started { index, name } => {
                    if names.len() <= index {
                        names.resize(index + 1, String::new());
                    }
                    names[index] = name.clone();
                    if arguments.events {
                        push(
                            &mut output,
                            streaming,
                            format!("event start {index} {name}\n"),
                        );
                    }
                }
                BatchEvent::Step { index, label } => {
                    if arguments.events {
                        push(
                            &mut output,
                            streaming,
                            format!("event step {index} {}\n", label.text(language).trim()),
                        );
                    }
                }
                BatchEvent::Progress { index, done, total } => {
                    if arguments.events {
                        push(
                            &mut output,
                            streaming,
                            format!("event progress {index} {done} {total}\n"),
                        );
                    }
                }
                BatchEvent::Dataset { index, outcome } => {
                    let name = names
                        .get(index)
                        .filter(|name| !name.is_empty())
                        .cloned()
                        .unwrap_or_else(|| (index + 1).to_string());
                    match outcome {
                        Outcome::Complete {
                            objects,
                            detail,
                            resumed,
                        } => {
                            let suffix = match resumed {
                                true => " (resumed)",
                                false => "",
                            };
                            let detail = detail.trim();
                            if arguments.events {
                                let status = match resumed {
                                    true => "resumed",
                                    false => "ok",
                                };
                                push(
                                    &mut output,
                                    streaming,
                                    format!(
                                        "event dataset {index} {name} {status} {objects} {detail}\n"
                                    ),
                                );
                            } else {
                                push(
                                    &mut output,
                                    streaming,
                                    format!("ok {name} {objects} objects {detail}{suffix}\n"),
                                );
                            }
                        }
                        Outcome::Failed { detail } => {
                            failures += 1;
                            let detail = detail.text(language).trim().to_string();
                            if arguments.events {
                                push(
                                    &mut output,
                                    streaming,
                                    format!("event dataset {index} {name} failed {detail}\n"),
                                );
                            } else {
                                push(&mut output, streaming, format!("failed {name} {detail}\n"));
                            }
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    for row in &report.groups {
                        let kind = grana_i18n::measure::column(language, &row.kind);
                        let group = match row.group.is_empty() {
                            true => String::new(),
                            false => format!("{} ", row.group),
                        };
                        if arguments.events {
                            push(
                                &mut output,
                                streaming,
                                format!(
                                    "event comparison {group}{} ({kind}) {} objects {} images\n",
                                    row.name, row.objects, row.images
                                ),
                            );
                        } else {
                            push(
                                &mut output,
                                streaming,
                                format!(
                                    "comparison {group}{} ({kind}) {} objects {} images\n",
                                    row.name, row.objects, row.images
                                ),
                            );
                        }
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        let line = grana_session::significance_test(language, &test.group_a, test);
                        if arguments.events {
                            push(
                                &mut output,
                                streaming,
                                format!("event significance {}\n", line.trim()),
                            );
                        } else {
                            push(&mut output, streaming, format!("{line}\n"));
                        }
                    }
                }
                BatchEvent::Failed(detail) => {
                    failures += 1;
                    let detail = detail.text(language).trim().to_string();
                    if arguments.events {
                        push(&mut output, streaming, format!("event failed {detail}\n"));
                    } else {
                        push(&mut output, streaming, format!("failed {detail}\n"));
                    }
                }
                BatchEvent::Done { cancelled } => {
                    if cancelled {
                        failures += 1;
                    }
                    if arguments.events {
                        push(
                            &mut output,
                            streaming,
                            format!("event done cancelled={cancelled}\n"),
                        );
                    }
                    break;
                }
            },
            grana_pipeline::BatchPoll::Empty => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            grana_pipeline::BatchPoll::Closed => {
                let detail = "the batch stopped before it finished".to_string();
                return Err(match streaming {
                    true => Error::failed(detail),
                    false => Error::failed_with(detail, output),
                });
            }
        }
    }
    if failures > 0 {
        let detail = format!("{failures} batch item(s) failed");
        return Err(match streaming {
            true => Error::failed(detail),
            false => Error::failed_with(detail, output),
        });
    }
    Ok(output)
}

fn start_control_reader(enabled: bool) -> Option<Receiver<String>> {
    if !enabled {
        return None;
    }
    let (sender, receiver) = std::sync::mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("grana-control".to_string())
        .spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else {
                    break;
                };
                if sender.send(line).is_err() {
                    break;
                }
            }
        })
        .expect("the control reader starts");
    Some(receiver)
}

fn drain_controls(
    receiver: &Option<Receiver<String>>,
    control: &Control,
    datasets: usize,
    output: &mut String,
    streaming: bool,
) {
    let Some(receiver) = receiver else {
        return;
    };
    while let Ok(line) = receiver.try_recv() {
        let response = apply_control(&line, control, datasets);
        if !response.is_empty() {
            push(output, streaming, format!("control {response}\n"));
        }
    }
}

fn apply_control(line: &str, control: &Control, datasets: usize) -> String {
    let line = line.trim();
    if line.is_empty() {
        return String::new();
    }
    let mut parts = line.split_whitespace();
    let verb = parts.next().unwrap_or_default();
    match verb {
        "pause" => {
            control.pause();
            "ok pause".to_string()
        }
        "resume" => {
            control.resume();
            "ok resume".to_string()
        }
        "cancel" => {
            control.cancel();
            "ok cancel".to_string()
        }
        "adopt" => {
            let Some(path) = parts.next() else {
                return "error adopt needs a protocol path".to_string();
            };
            if parts.next().is_some() {
                return "error adopt takes one protocol path".to_string();
            }
            match Protocol::read(&PathBuf::from(path)) {
                Ok(protocol) => {
                    let digest = protocol.digest();
                    control.adopt(protocol);
                    format!("ok adopt {digest}")
                }
                Err(error) => format!("error adopt {error}"),
            }
        }
        "correct" => {
            let (Some(index), Some(path)) = (parts.next(), parts.next()) else {
                return "error correct needs a dataset index and protocol path".to_string();
            };
            if parts.next().is_some() {
                return "error correct takes a dataset index and protocol path".to_string();
            }
            let Ok(index) = index.parse::<usize>() else {
                return "error correct needs a zero-based dataset index".to_string();
            };
            if index >= datasets {
                return format!("error correct dataset index {index} lies outside {datasets}");
            }
            match Protocol::read(&PathBuf::from(path)) {
                Ok(protocol) => {
                    let digest = protocol.digest();
                    control.record_correction(index, protocol);
                    format!("ok correct {index} {digest}")
                }
                Err(error) => format!("error correct {error}"),
            }
        }
        "clear" => {
            let Some(index) = parts.next() else {
                return "error clear needs a dataset index".to_string();
            };
            if parts.next().is_some() {
                return "error clear takes one dataset index".to_string();
            }
            let Ok(index) = index.parse::<usize>() else {
                return "error clear needs a zero-based dataset index".to_string();
            };
            if index >= datasets {
                return format!("error clear dataset index {index} lies outside {datasets}");
            }
            control.clear_correction(index);
            format!("ok clear {index}")
        }
        other => format!(
            "error unknown command {other}; use pause, resume, cancel, adopt, correct or clear"
        ),
    }
}
