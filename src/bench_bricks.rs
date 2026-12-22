use crate::command::BenchBricksArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: BenchBricksArgs) -> Result<String, Error> {
    if arguments.bricks == 0 {
        return Err(Error::invalid_hint(
            "--bricks counts at least one brick",
            "pass --bricks 256",
        ));
    }
    if arguments.repeats == 0 {
        return Err(Error::invalid_hint(
            "--repeats counts at least one sweep",
            "pass --repeats 3",
        ));
    }
    if arguments.read.is_empty() || arguments.read.contains(&0) {
        return Err(Error::invalid_hint(
            "--read lists positive worker counts",
            "pass --read 1,2,4,8",
        ));
    }
    let config = crate::app::bench::Config {
        dataset: arguments.input.clone().into(),
        level: arguments.level,
        bricks: arguments.bricks,
        repeats: arguments.repeats,
        reads: arguments.read,
        seed: arguments.seed,
    };
    let report = crate::app::bench::run(&config).map_err(|detail| {
        Error::hinted(
            detail,
            "run grana inspect on the dataset to check its readable levels and channels",
        )
        .coded(Code::Input)
    })?;
    let text = render(&report);
    match arguments.output {
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|error| {
                    Error::hinted(
                        format!("failed to create {}: {error}", parent.display()),
                        "choose a writable output report path",
                    )
                    .coded(Code::Output)
                })?;
            }
            std::fs::write(&path, &text).map_err(|error| {
                Error::hinted(
                    format!("failed to write {}: {error}", path.display()),
                    "choose a writable output report path",
                )
                .coded(Code::Output)
            })?;
            Ok(format!("{}\n", path.display()))
        }
        None => Ok(text),
    }
}

fn number(value: f64) -> String {
    format!("{value:.4}")
}

fn quantiles(out: &mut String, name: &str, quantiles: &crate::app::bench::Quantiles) {
    out.push_str(&format!("{name}_mean_ms = {}\n", number(quantiles.mean_ms)));
    out.push_str(&format!("{name}_p50_ms = {}\n", number(quantiles.p50_ms)));
    out.push_str(&format!("{name}_p90_ms = {}\n", number(quantiles.p90_ms)));
    out.push_str(&format!("{name}_max_ms = {}\n", number(quantiles.max_ms)));
}

fn render(report: &crate::app::bench::Report) -> String {
    let mut out = String::new();
    out.push_str(&format!("dataset = {}\n", toml_string(&report.dataset)));
    out.push_str(&format!("level = {}\n", report.level));
    out.push_str(&format!(
        "grid = [{}, {}, {}]\n",
        report.grid[0], report.grid[1], report.grid[2]
    ));
    out.push_str(&format!("channels = {}\n", report.channels));
    out.push_str(&format!("brick_bytes = {}\n", report.brick_bytes));
    out.push_str(&format!("logical_cores = {}\n", report.logical_cores));
    out.push_str(&format!("open_ms = {}\n", number(report.open_ms)));
    for run in &report.runs {
        out.push_str("[[run]]\n");
        out.push_str(&format!("workers = {}\n", run.workers));
        out.push_str(&format!("repeat = {}\n", run.repeat));
        out.push_str(&format!("bricks = {}\n", run.bricks));
        out.push_str(&format!("wall_ms = {}\n", number(run.wall_ms)));
        out.push_str(&format!("bytes = {}\n", run.bytes));
        out.push_str(&format!(
            "bricks_per_second = {}\n",
            number(run.bricks_per_second)
        ));
        out.push_str(&format!(
            "megabytes_per_second = {}\n",
            number(run.megabytes_per_second)
        ));
        out.push_str(&format!("checksum = {}\n", run.checksum));
        out.push_str(&format!("checksums_match = {}\n", run.checksums_match));
        quantiles(&mut out, "latency", &run.latency);
        quantiles(&mut out, "queue", &run.queue);
        quantiles(&mut out, "read", &run.read);
        quantiles(&mut out, "pack", &run.pack);
        out.push_str(&format!(
            "utilization = {}\n",
            number(f64::from(run.utilization))
        ));
        out.push_str(&format!("saturated = {}\n", number(run.saturated)));
        out.push_str(&format!("decoded_bytes = {}\n", run.decoded_bytes));
        out.push_str(&format!(
            "amplification = {}\n",
            number(f64::from(run.amplification))
        ));
        out.push_str(&format!("plane_served = {}\n", run.plane_served));
        out.push_str(&format!("plane_reused = {}\n", run.plane_reused));
        out.push_str(&format!("plane_built = {}\n", run.plane_built));
        out.push_str(&format!("plane_disk_bytes = {}\n", run.plane_disk_bytes));
        out.push_str(&format!(
            "plane_computed_bytes = {}\n",
            run.plane_computed_bytes
        ));
        let reuse_rate = if run.plane_served == 0 {
            0.0
        } else {
            run.plane_reused as f64 / run.plane_served as f64
        };
        out.push_str(&format!("plane_reuse_rate = {}\n", number(reuse_rate)));
    }
    out
}

fn toml_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}
