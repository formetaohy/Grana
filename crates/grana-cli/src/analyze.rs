use std::path::PathBuf;
use std::sync::Arc;

use grana_event::{Control as Input, Stream};
use grana_pipeline::{Batch, BatchEvent, Control, Outcome, Plan, discover};
use grana_protocol::Protocol;

use crate::Error;
use crate::command::AnalyzeArgs;

pub(crate) fn run(arguments: AnalyzeArgs) -> Result<String, Error> {
    if arguments.jobs == Some(0) {
        return Err(Error::invalid_hint(
            "--jobs must be positive",
            "omit --jobs or pass 1..16",
        ));
    }
    let memory = match arguments.memory_budget {
        Some(0) => {
            return Err(Error::invalid_hint(
                "--memory-budget must be positive MiB",
                "pass --memory-budget 2048",
            ));
        }
        Some(mib) if mib > (u64::MAX >> 20) => {
            return Err(Error::invalid_hint(
                "--memory-budget is too large",
                "pass a smaller --memory-budget",
            ));
        }
        Some(mib) => Some(mib << 20),
        None => None,
    };
    let protocol = Protocol::read(&arguments.protocol)?;
    let filter = crate::plate::PlateFilter::new(&arguments.plate.well, arguments.plate.field)?;
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let discovered = discover(&arguments.datasets, protocol.stitch()).map_err(|error| {
        let hint = crate::recovery::fault_hint(crate::recovery::Command::Analyze, &error).or(Some(
            "pass an existing dataset path or a folder of datasets",
        ));
        Error::failed(format!(
            "failed to read datasets in {}: {error}",
            arguments.datasets.display()
        ))
        .coded(crate::Code::Input)
        .with_hint(hint)
    })?;
    if discovered.is_empty() {
        return Err(Error::invalid_hint(
            format!("{} holds no dataset", arguments.datasets.display()),
            "pass a folder of datasets or a single dataset path",
        ));
    }
    let datasets = discovered
        .into_iter()
        .filter(|dataset| match dataset.well_key() {
            Some(well) => filter.matches(well.label(), well.row(), well.column(), well.field()),
            None => !filter.active(),
        })
        .map(|dataset| dataset.with_selection(group.clone(), selection.clone()))
        .collect::<Vec<_>>();
    if datasets.is_empty() {
        return Err(Error::invalid_hint(
            format!(
                "no dataset in {} matches the plate filter",
                arguments.datasets.display()
            ),
            "adjust --well or --field; grana inspect on the plate lists its wells and fields",
        ));
    }
    grana_plan::validate_target("analyze", &arguments.output, grana_plan::Shape::Directory)
        .map_err(|error| {
            Error::failed(error.to_string())
                .coded(crate::Code::Output)
                .with_hint(Some(
                    "pass an output directory path that is absent or writable",
                ))
        })?;
    let plan = Plan {
        protocol,
        datasets,
        output: arguments.output.clone(),
        jobs: arguments.jobs.unwrap_or_else(grana_pipeline::default_jobs),
        memory,
        project: arguments.project,
        channels: arguments.channels,
        resume: arguments.resume,
        capture: Some(Arc::new(crate::capture::OfflineCapture::new())),
        clock: grana_pipeline::Clock::default(),
    };
    let fingerprint = plan
        .fingerprint(&grana_sync::Cancel::new())
        .map_err(|fault| Error::failed(fault.to_string()))?;
    let state = grana_plan::State::of("analyze", &plan.output, &fingerprint);
    let mut preview = grana_plan::Plan::new("analyze", &plan.output, fingerprint.clone(), state)
        .step(
            "protocol",
            format!("digest {} jobs {}", plan.protocol.digest(), plan.jobs),
        )
        .step(
            "options",
            format!("project={} channels={}", plan.project, plan.channels),
        );
    if let Some(mib) = arguments.memory_budget {
        preview = preview.step("memory", format!("mem_mib={mib}"));
    }
    for (index, dataset) in plan.datasets.iter().enumerate() {
        preview = preview.step("dataset", format!("{index} {}", dataset.label()));
    }
    let mut stream = Stream::new(arguments.events, arguments.control);
    stream.emit("plan", preview.event());
    if arguments.dry_run {
        return Ok(preview.dry_run());
    }
    if state == grana_plan::State::UpToDate {
        return Ok(preview.up_to_date());
    }
    let dataset_count = plan.datasets.len();
    let running = Batch::start(plan);
    let control = running.control();
    let mut input = Input::new(arguments.control, control.cancel_token());
    let mut names = Vec::new();
    let mut failures = 0usize;
    let mut over_budget = false;
    loop {
        input.poll(&mut stream, &mut |line| {
            apply_control(line, &control, dataset_count)
        });
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => match event {
                BatchEvent::Started { index, name } => {
                    if names.len() <= index {
                        names.resize(index + 1, String::new());
                    }
                    names[index] = name.clone();
                    stream.emit("start", format!("{index} {name}"));
                }
                BatchEvent::Step { index, label } => {
                    stream.emit("step", format!("{index} {}", label.text().trim()));
                }
                BatchEvent::Progress { index, done, total } => {
                    stream.progress(&index.to_string(), done, total);
                }
                BatchEvent::Resumed {
                    index,
                    stages,
                    steps,
                } => {
                    stream.emit("resumed", format!("{index} stages={stages} steps={steps}"));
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
                            ..
                        } => {
                            let suffix = match resumed {
                                true => " resumed",
                                false => "",
                            };
                            let detail = detail.trim();
                            if arguments.events {
                                let status = match resumed {
                                    true => "resumed",
                                    false => "ok",
                                };
                                match detail.is_empty() {
                                    true => stream.emit(
                                        "dataset",
                                        format!("{index} {name} {status} {objects}"),
                                    ),
                                    false => stream.emit(
                                        "dataset",
                                        format!("{index} {name} {status} {objects} {detail}"),
                                    ),
                                }
                            } else {
                                let detail = match detail.is_empty() {
                                    true => String::new(),
                                    false => format!(" {detail}"),
                                };
                                stream.line(format!("{name} objects={objects}{suffix}{detail}\n"));
                            }
                        }
                        Outcome::Failed { detail } => {
                            failures += 1;
                            let detail = detail.text().trim().to_string();
                            if arguments.events {
                                stream.emit("dataset", format!("{index} {name} failed {detail}"));
                            } else {
                                stream.line(format!("failed {name} {detail}\n"));
                            }
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    for row in &report.groups {
                        let kind = &row.kind;
                        let group = match row.group.is_empty() {
                            true => String::new(),
                            false => format!("group={} ", row.group),
                        };
                        if arguments.events {
                            stream.emit(
                                "comparison",
                                format!(
                                    "{group}{} kind={kind} objects={} images={}",
                                    row.name, row.objects, row.images
                                ),
                            );
                        } else {
                            stream.line(format!(
                                "comparison {group}{} kind={kind} objects={} images={}\n",
                                row.name, row.objects, row.images
                            ));
                        }
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        let line = grana_workspace::significance_test(&test.group_a, test);
                        if arguments.events {
                            stream.emit("significance", line.trim());
                        } else {
                            stream.line(format!("{line}\n"));
                        }
                    }
                }
                BatchEvent::Failed(detail) => {
                    failures += 1;
                    let detail = detail.text().trim().to_string();
                    if arguments.events {
                        stream.emit("failed", &detail);
                    } else {
                        stream.line(format!("failed {detail}\n"));
                    }
                }
                BatchEvent::Done { cancelled } => {
                    if cancelled {
                        failures += 1;
                    }
                    if let Some(budget) = memory {
                        over_budget = report_memory(&mut stream, budget);
                    }
                    stream.done(cancelled);
                    break;
                }
            },
            grana_pipeline::BatchPoll::Empty => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            grana_pipeline::BatchPoll::Closed => {
                let detail = "batch stopped before finishing".to_string();
                let hint = crate::recovery::text_hint(crate::recovery::Command::Analyze, &detail)
                    .or(Some(
                        "rerun with --resume to continue from verified checkpoints",
                    ));
                return Err(match stream.streaming() {
                    true => Error::failed(detail),
                    false => Error::failed_with(detail, stream.finish()),
                }
                .with_hint(hint));
            }
        }
    }
    if failures > 0 {
        let detail = format!("{failures} batch item(s) failed");
        let hint = match over_budget {
            true => "raise --memory-budget or lower --jobs, then rerun with --resume",
            false => "fix the failing dataset or protocol, then rerun with --resume",
        };
        let error = match stream.streaming() {
            true => Error::failed(detail),
            false => Error::failed_with(detail, stream.finish()),
        };
        let error = match over_budget {
            true => error.coded(crate::Code::Budget),
            false => error,
        };
        return Err(error.with_hint(Some(hint)));
    }
    if arguments.output.is_dir() {
        grana_artifact::record_path_with("analyze", &arguments.output, Some(&fingerprint))
            .map_err(|error| Error::failed(format!("batch finished but {error}")))?;
    }
    Ok(stream.finish())
}

fn report_memory(stream: &mut Stream, budget: u64) -> bool {
    let peak = grana_metric::Metrics::capture().peak_memory_bytes();
    let over = peak > budget;
    if over {
        stream.emit(
            "memory",
            format!(
                "mem_peak={peak} mem_budget={budget} over_mem=true hint=raise --memory-budget or lower --jobs"
            ),
        );
    } else {
        stream.emit(
            "memory",
            format!("mem_peak={peak} mem_budget={budget} over_mem=false"),
        );
    }
    over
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
