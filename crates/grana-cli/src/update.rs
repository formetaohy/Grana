use serde::Serialize;

use crate::Error;
use crate::output::Reply;

#[derive(Serialize)]
struct CheckResult {
    current: String,
    latest: String,
    available: bool,
}

#[derive(Serialize)]
struct UpdateResult {
    current: String,
    latest: String,
    available: bool,
    updated: bool,
}

pub(crate) fn run(check: bool) -> Result<Reply, Error> {
    if check {
        return check_update();
    }
    match grana_update::run()? {
        grana_update::Outcome::UpToDate { current } => {
            let text = format!("grana {current} is up to date\n");
            Reply::new(
                text,
                UpdateResult {
                    current: current.to_string(),
                    latest: current.to_string(),
                    available: false,
                    updated: false,
                },
            )
        }
        grana_update::Outcome::Updated { from, to } => {
            let text = format!("updated grana {from} -> {to}\n");
            Reply::new(
                text,
                UpdateResult {
                    current: from.to_string(),
                    latest: to.to_string(),
                    available: true,
                    updated: true,
                },
            )
        }
    }
}

fn check_update() -> Result<Reply, Error> {
    let current = grana_update::current();
    let latest = grana_update::check()?;
    let available = latest.is_some();
    let target = latest.unwrap_or_else(|| current.clone());
    let text = if available {
        format!("update available {current} -> {target}\n")
    } else {
        format!("grana {current} is up to date\n")
    };
    Reply::new(
        text,
        CheckResult {
            current: current.to_string(),
            latest: target.to_string(),
            available,
        },
    )
}
