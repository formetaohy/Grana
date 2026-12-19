use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::Error;
use crate::command::AnalyzeArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct DatasetRow {
    name: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    objects: Option<usize>,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    resumed: Option<bool>,
}

#[derive(Serialize)]
struct ComparisonRow {
    group: String,
    key: String,
    name: String,
    kind: String,
    objects: usize,
    images: usize,
}

#[derive(Serialize)]
struct TestRow {
    group_a: String,
    group_b: String,
    key: String,
    name: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    frame: Option<u32>,
    p: f64,
    q: f64,
    rank_p: f64,
    rank_q: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect: Option<f64>,
    significant: bool,
}

#[derive(Serialize)]
struct AnalyzeResult {
    output: String,
    failures: usize,
    datasets: Vec<DatasetRow>,
    comparisons: Vec<ComparisonRow>,
    tests: Vec<TestRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
}

pub(crate) fn run(arguments: AnalyzeArgs) -> Result<Reply, Error> {
    use grana_pipeline::{Batch, BatchEvent, Outcome, Plan, discover};
    use grana_protocol::Protocol;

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
    let language = grana_i18n::Language::English;
    let mut names = Vec::new();
    let mut text = String::new();
    let mut failures = 0usize;
    let mut dataset_rows = Vec::new();
    let mut comparisons = Vec::new();
    let mut tests = Vec::new();
    let mut errors = Vec::new();
    loop {
        match running.poll() {
            grana_pipeline::BatchPoll::Event(event) => match event {
                BatchEvent::Started { index, name } => {
                    if names.len() <= index {
                        names.resize(index + 1, String::new());
                    }
                    names[index] = name;
                }
                BatchEvent::Step { .. } | BatchEvent::Progress { .. } => {}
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
                            let detail = detail.trim().to_string();
                            let suffix = match resumed {
                                true => " (resumed)",
                                false => "",
                            };
                            text.push_str(&format!(
                                "ok {name} {objects} objects {detail}{suffix}\n"
                            ));
                            dataset_rows.push(DatasetRow {
                                name,
                                status: "complete",
                                objects: Some(objects),
                                detail,
                                resumed: Some(resumed),
                            });
                        }
                        Outcome::Failed { detail } => {
                            let detail = detail.text(language).trim().to_string();
                            text.push_str(&format!("failed {name} {detail}\n"));
                            failures += 1;
                            dataset_rows.push(DatasetRow {
                                name,
                                status: "failed",
                                objects: None,
                                detail,
                                resumed: None,
                            });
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
                        text.push_str(&format!(
                            "comparison {group}{} ({kind}) {} objects {} images\n",
                            row.name, row.objects, row.images
                        ));
                        comparisons.push(ComparisonRow {
                            group: row.group.clone(),
                            key: row.key.clone(),
                            name: row.name.clone(),
                            kind: row.kind.clone(),
                            objects: row.objects,
                            images: row.images,
                        });
                    }
                    for test in &report.tests {
                        tests.push(TestRow {
                            group_a: test.group_a.clone(),
                            group_b: test.group_b.clone(),
                            key: test.key.clone(),
                            name: test.name.clone(),
                            kind: test.kind.clone(),
                            frame: test.frame,
                            p: test.p(),
                            q: test.q(),
                            rank_p: test.rank_p(),
                            rank_q: test.rank_q(),
                            effect: test.effect,
                            significant: test.significant(),
                        });
                        if test.significant() {
                            text.push_str(&format!(
                                "{}\n",
                                grana_session::significance_test(language, &test.group_a, test)
                            ));
                        }
                    }
                }
                BatchEvent::Failed(detail) => {
                    let detail = detail.text(language).trim().to_string();
                    text.push_str(&format!("failed {detail}\n"));
                    errors.push(detail);
                    failures += 1;
                }
                BatchEvent::Done { cancelled } => {
                    if cancelled {
                        failures += 1;
                    }
                    break;
                }
            },
            grana_pipeline::BatchPoll::Empty => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            grana_pipeline::BatchPoll::Closed => {
                let reply = build_reply(
                    text,
                    &arguments.output,
                    failures,
                    dataset_rows,
                    comparisons,
                    tests,
                    errors,
                )?;
                return Err(Error::failed_with(
                    "the batch stopped before it finished",
                    reply,
                ));
            }
        }
    }
    let reply = build_reply(
        text,
        &arguments.output,
        failures,
        dataset_rows,
        comparisons,
        tests,
        errors,
    )?;
    if failures > 0 {
        return Err(Error::failed_with(
            format!("{failures} batch item(s) failed"),
            reply,
        ));
    }
    Ok(reply)
}

fn build_reply(
    text: String,
    output: &Path,
    failures: usize,
    datasets: Vec<DatasetRow>,
    comparisons: Vec<ComparisonRow>,
    tests: Vec<TestRow>,
    errors: Vec<String>,
) -> Result<Reply, Error> {
    Reply::new(
        text,
        AnalyzeResult {
            output: output.display().to_string(),
            failures,
            datasets,
            comparisons,
            tests,
            errors,
        },
    )
}
