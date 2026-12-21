mod report;

use std::path::PathBuf;
use std::sync::Arc;

use grana_event::{Control as Input, Event, Stream};
use grana_pipeline::{Batch, BatchEvent, Control, Outcome, Plan, discover};
use grana_protocol::Protocol;

use crate::command::AnalyzeArgs;
use crate::{Code, Error};
use report::{ComparisonRow, DatasetRow};

pub(crate) fn run(arguments: AnalyzeArgs) -> Result<String, Error> {
    let jobs = crate::resources::job_limit(arguments.jobs.jobs, 16, "--jobs", "pass --jobs 1..16")?;
    let memory = crate::resources::mib_bytes(
        arguments.memory.memory_budget,
        "--memory-budget",
        "pass --memory-budget 2048",
    )?;
    let protocol = Protocol::read(&arguments.protocol)?;
    let filter = crate::plate::PlateFilter::new(&arguments.plate.well, arguments.plate.field)?;
    let layout = arguments
        .layout
        .map(|layout| layout.layout())
        .unwrap_or(grana_board::PlateLayout::Well);
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let discovered = discover(&arguments.datasets, protocol.stitch()).map_err(|error| {
        let hint = crate::recovery::fault_hint(crate::recovery::Command::Analyze, &error).or(Some(
            "pass an existing dataset path or a folder of datasets",
        ));
        Error::failed(format!(
            "failed to read datasets in {}: {error}",
            arguments.datasets.display()
        ))
        .coded(Code::Input)
        .with_hint(hint)
    })?;
    if discovered.is_empty() {
        return Err(Error::invalid_hint(
            format!("{} holds no dataset", arguments.datasets.display()),
            "pass a folder of datasets or a single dataset path",
        ));
    }
    let total_fields = discovered
        .iter()
        .filter(|dataset| dataset.well_key().is_some())
        .count();
    let meta = grana_image::plate_at(&arguments.datasets)
        .ok()
        .flatten()
        .map(|plate| grana_pipeline::PlateMeta {
            name: plate.name().to_string(),
            format: plate.format().to_string(),
            rows: plate.rows(),
            columns: plate.columns(),
            row_names: plate.row_names().to_vec(),
            column_names: plate.column_names().to_vec(),
        });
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
            Error::hinted(
                error.to_string(),
                "pass an output directory path that is absent or writable",
            )
            .coded(Code::Output)
        })?;
    let plan = Plan {
        protocol,
        datasets,
        output: arguments.output.clone(),
        jobs: jobs.unwrap_or_else(grana_pipeline::default_jobs),
        memory,
        project: arguments.project,
        channels: arguments.channels,
        resume: arguments.resume,
        plate_report: grana_pipeline::PlateReportOptions {
            layout,
            wells: filter.wells().to_vec(),
            field: filter.field(),
            total_fields,
            meta,
        },
        capture: Some(Arc::new(crate::capture::OfflineCapture::new())),
        clock: grana_pipeline::Clock::default(),
    };
    let fingerprint = plan
        .fingerprint(&grana_sync::Cancel::new())
        .map_err(|fault| Error::failed(fault.to_string()).coded(Code::Input))?;
    let state = grana_plan::State::of("analyze", &plan.output, &fingerprint);
    let mut preview = grana_plan::Plan::new("analyze", &plan.output, fingerprint.clone(), state)
        .step(
            "protocol",
            format!("digest {}, jobs {}", plan.protocol.digest(), plan.jobs),
        )
        .step(
            "options",
            format!(
                "project {}, channels {}",
                crate::format::on_off(plan.project),
                crate::format::on_off(plan.channels)
            ),
        );
    if let Some(mib) = arguments.memory.memory_budget {
        preview = preview.step("memory", format!("{mib} MiB"));
    }
    for (index, dataset) in plan.datasets.iter().enumerate() {
        preview = preview.step("dataset", format!("{index} {}", dataset.label()));
    }
    let events = arguments.execution.events;
    let control = arguments.execution.control;
    let mut stream = Stream::new(events, control);
    stream.start("analyze", arguments.protocol.display());
    stream.emit(crate::plan::event(&preview));
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&preview));
    }
    if state == grana_plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&preview));
    }
    let dataset_count = plan.datasets.len();
    let running = Batch::start(plan);
    let control = running.control();
    let mut input = Input::new(arguments.execution.control, control.cancel_token());
    let mut names = Vec::new();
    let mut failures = 0usize;
    let mut over_budget = false;
    let mut datasets = Vec::new();
    let mut comparisons = Vec::new();
    let mut significance = Vec::new();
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
                    stream.emit(
                        Event::new("dataset")
                            .field("index", index)
                            .field("name", name)
                            .field("status", "start"),
                    );
                }
                BatchEvent::Step { index, label } => {
                    stream.emit(
                        Event::new("step")
                            .field("index", index)
                            .field("detail", label.text().trim()),
                    );
                }
                BatchEvent::Progress { index, done, total } => {
                    stream.progress(&index.to_string(), done, total);
                }
                BatchEvent::Resumed {
                    index,
                    stages,
                    steps,
                } => {
                    stream.emit(
                        Event::new("resumed")
                            .field("index", index)
                            .field("stages", stages)
                            .field("steps", steps),
                    );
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
                            let detail = detail.trim().to_string();
                            if events {
                                let status = match resumed {
                                    true => "resumed",
                                    false => "ok",
                                };
                                let mut event = Event::new("dataset")
                                    .field("index", index)
                                    .field("name", name)
                                    .field("status", status)
                                    .field("objects", objects);
                                if !detail.is_empty() {
                                    event = event.field("detail", detail);
                                }
                                stream.emit(event);
                            } else {
                                datasets.push(DatasetRow {
                                    name,
                                    status: match resumed {
                                        true => "resumed",
                                        false => "ok",
                                    },
                                    objects: Some(objects),
                                    detail,
                                });
                            }
                        }
                        Outcome::Failed { detail } => {
                            failures += 1;
                            let detail = detail.text().trim().to_string();
                            if events {
                                stream.emit(
                                    Event::new("dataset")
                                        .field("index", index)
                                        .field("name", name)
                                        .field("status", "failed")
                                        .field("detail", detail),
                                );
                            } else {
                                datasets.push(DatasetRow {
                                    name,
                                    status: "failed",
                                    objects: None,
                                    detail,
                                });
                            }
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    for row in &report.groups {
                        let kind = &row.kind;
                        if events {
                            let mut event = Event::new("comparison");
                            if !row.group.is_empty() {
                                event = event.field("group", &row.group);
                            }
                            event = event
                                .field("name", &row.name)
                                .field("kind", kind)
                                .field("objects", row.objects)
                                .field("images", row.images);
                            stream.emit(event);
                        } else {
                            comparisons.push(ComparisonRow {
                                group: row.group.clone(),
                                name: row.name.clone(),
                                kind: row.kind.clone(),
                                objects: row.objects,
                                images: row.images,
                            });
                        }
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        let line = report::significance_line(&test.group_a, test);
                        if events {
                            stream.emit(Event::new("significance").field("detail", line.trim()));
                        } else {
                            significance.push(line);
                        }
                    }
                }
                BatchEvent::Failed(detail) => {
                    failures += 1;
                    let detail = detail.text().trim().to_string();
                    if events {
                        stream.emit(Event::new("failed").field("detail", &detail));
                    } else {
                        datasets.push(DatasetRow {
                            name: "batch".to_string(),
                            status: "failed",
                            objects: None,
                            detail,
                        });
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
                .coded(Code::Failed)
                .with_hint(hint));
            }
        }
    }
    if !events {
        stream.line(report::render(&datasets, &comparisons, &significance));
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
            true => error.coded(Code::Budget),
            false => error.coded(Code::Failed),
        };
        return Err(error.with_hint(Some(hint)));
    }
    if arguments.output.is_dir() {
        grana_artifact::record_path_with("analyze", &arguments.output, Some(&fingerprint))
            .map_err(|error| {
                Error::hinted(
                    format!("batch finished but {error}"),
                    "check the output folder permissions",
                )
                .coded(Code::Output)
            })?;
    }
    Ok(stream.finish())
}

fn report_memory(stream: &mut Stream, budget: u64) -> bool {
    let peak = grana_metric::Metrics::capture().peak_memory_bytes();
    let over = peak > budget;
    let mut event = Event::new("memory")
        .field("mem_peak", peak)
        .field("mem_budget", budget)
        .field("over_mem", over);
    if over {
        event = event.field("hint", "raise --memory-budget or lower --jobs");
    }
    stream.emit(event);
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
