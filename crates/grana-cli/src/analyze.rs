use std::sync::Arc;

use crate::Error;
use crate::command::AnalyzeArgs;

pub(crate) fn run(arguments: AnalyzeArgs) -> Result<String, Error> {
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
        output: arguments.output,
        jobs: arguments.jobs.unwrap_or_else(grana_pipeline::default_jobs),
        project: arguments.project,
        channels: arguments.channels,
        capture: Some(Arc::new(crate::capture::OfflineCapture::new())),
        clock: grana_pipeline::Clock::default(),
    });
    let language = grana_i18n::Language::English;
    let mut names = Vec::new();
    let mut output = String::new();
    let mut failures = 0usize;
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
                            let suffix = match resumed {
                                true => " (resumed)",
                                false => "",
                            };
                            output.push_str(&format!(
                                "ok {name} {objects} objects {}{suffix}\n",
                                detail.trim()
                            ));
                        }
                        Outcome::Failed { detail } => {
                            output.push_str(&format!(
                                "failed {name} {}\n",
                                detail.text(language).trim()
                            ));
                            failures += 1;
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
                        output.push_str(&format!(
                            "comparison {group}{} ({kind}) {} objects {} images\n",
                            row.name, row.objects, row.images
                        ));
                    }
                    for test in report.tests.iter().filter(|test| test.significant()) {
                        output.push_str(&format!(
                            "{}\n",
                            grana_session::significance_test(language, &test.group_a, test)
                        ));
                    }
                }
                BatchEvent::Failed(detail) => {
                    output.push_str(&format!("failed {}\n", detail.text(language).trim()));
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
                return Err(Error::failed_with(
                    "the batch stopped before it finished",
                    output,
                ));
            }
        }
    }
    if failures > 0 {
        return Err(Error::failed_with(
            format!("{failures} batch item(s) failed"),
            output,
        ));
    }
    Ok(output)
}
