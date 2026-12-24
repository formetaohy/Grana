mod report;

use std::sync::Arc;

use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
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
    let spacing = crate::resources::spacing(
        arguments.spacing.as_deref(),
        "--spacing",
        "pass --spacing 0.2,0.2,1.0",
    )?;
    let filter = crate::plate::PlateFilter::new(&arguments.plate.well, arguments.plate.field)?;
    let layout = arguments
        .layout
        .map(|layout| layout.layout())
        .unwrap_or(grana_figure::PlateLayout::Well);
    let time_pages = arguments.selection.time_pages || protocol.time_pages();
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
    grana_artifact::plan::validate_target(
        "analyze",
        &arguments.output,
        grana_artifact::plan::Shape::Directory,
    )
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
        spacing,
        time_pages,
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
        .fingerprint(&grana_base::sync::Cancel::new())
        .map_err(|fault| Error::failed(fault.to_string()).coded(Code::Input))?;
    let state = grana_artifact::plan::State::of("analyze", &plan.output, &fingerprint);
    let mut preview =
        grana_artifact::plan::Plan::new("analyze", &plan.output, fingerprint.clone(), state)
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
    let mut progress = crate::progress::Progress::new();
    if arguments.execution.dry_run {
        return Ok(crate::plan::dry_run(&preview));
    } else if state == grana_artifact::plan::State::UpToDate {
        return Ok(crate::plan::up_to_date(&preview));
    }
    let dataset_count = plan.datasets.len();
    let running = Batch::start(plan);
    let mut names = Vec::new();
    let mut labels = vec![String::new(); dataset_count];
    let mut failures = 0usize;
    let mut over_budget = false;
    let mut datasets = Vec::new();
    let mut comparisons = Vec::new();
    let mut significance = Vec::new();
    loop {
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => match event {
                BatchEvent::Started { index, name } => {
                    if names.len() <= index {
                        names.resize(index + 1, String::new());
                    }
                    names[index] = name;
                }
                BatchEvent::Step { index, label } => {
                    let label =
                        format!("[{}/{}] {}", index + 1, dataset_count, label.text().trim());
                    if labels.get(index).is_some_and(|held| held != &label) {
                        labels[index] = label.clone();
                        progress.stage(&label);
                    }
                }
                BatchEvent::Progress { done, total, .. } => {
                    if dataset_count == 1
                        && let Some(label) = labels.first()
                        && !label.is_empty()
                    {
                        progress.update(label, done, total);
                    }
                }
                BatchEvent::Resumed { .. } => {}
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
                            datasets.push(DatasetRow {
                                name,
                                status: match resumed {
                                    true => "resumed",
                                    false => "ok",
                                },
                                objects: Some(objects),
                                detail: detail.trim().to_string(),
                            });
                        }
                        Outcome::Failed { detail } => {
                            failures += 1;
                            datasets.push(DatasetRow {
                                name,
                                status: "failed",
                                objects: None,
                                detail: detail.text().trim().to_string(),
                            });
                        }
                    }
                }
                BatchEvent::Comparison(report) => {
                    for row in &report.groups {
                        comparisons.push(ComparisonRow {
                            group: row.group.clone(),
                            name: row.name.clone(),
                            kind: row.kind.clone(),
                            objects: row.objects,
                            images: row.images,
                        });
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        significance.push(report::significance_line(&test.group_a, test));
                    }
                }
                BatchEvent::Failed(detail) => {
                    failures += 1;
                    datasets.push(DatasetRow {
                        name: "batch".to_string(),
                        status: "failed",
                        objects: None,
                        detail: detail.text().trim().to_string(),
                    });
                }
                BatchEvent::Done { cancelled } => {
                    if cancelled {
                        failures += 1;
                    }
                    if let Some(budget) = memory {
                        over_budget = report_memory(budget);
                    }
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
                return Err(Error::failed(detail).coded(Code::Failed).with_hint(hint));
            }
        }
    }
    progress.finish();
    let output = report::render(&datasets, &comparisons, &significance);
    if failures > 0 {
        let detail = format!("{failures} batch item(s) failed");
        let hint = match over_budget {
            true => "raise --memory-budget or lower --jobs, then rerun with --resume",
            false => "fix the failing dataset or protocol, then rerun with --resume",
        };
        let code = match over_budget {
            true => Code::Budget,
            false => Code::Failed,
        };
        return Err(Error::failed_with(detail, output)
            .coded(code)
            .with_hint(Some(hint)));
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
    Ok(output)
}

fn report_memory(budget: u64) -> bool {
    let peak = grana_artifact::metric::Metrics::capture().peak_memory_bytes();
    let over = peak > budget;
    if over {
        grana_base::alert!(
            "warn memory peak {peak} bytes exceeds --memory-budget {budget} bytes; raise --memory-budget or lower --jobs, then rerun with --resume"
        );
    }
    over
}
