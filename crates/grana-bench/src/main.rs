use std::path::PathBuf;
use std::process::ExitCode;

use grana_bench::{Config, Report};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match parse(&arguments)
        .and_then(|(config, output)| grana_bench::run(&config).map(|report| (report, output)))
    {
        Ok((report, output)) => {
            let text = render(&report);
            match output {
                Some(path) => match std::fs::write(&path, text) {
                    Ok(()) => {
                        println!("{}", path.display());
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("failed to write {}: {error}", path.display());
                        ExitCode::FAILURE
                    }
                },
                None => {
                    println!("{text}");
                    ExitCode::SUCCESS
                }
            }
        }
        Err(detail) => {
            eprintln!("{detail}");
            eprintln!(
                "usage: grana-bench <dataset> [--level N] [--bricks N] [--repeats N] [--read a,b,c] [--seed N] [--output report.toml]"
            );
            ExitCode::FAILURE
        }
    }
}

fn parse(arguments: &[String]) -> Result<(Config, Option<PathBuf>), String> {
    let mut config = Config::default();
    let mut output = None;
    let mut dataset = None;
    let mut index = 0;
    while index < arguments.len() {
        let value = arguments[index].as_str();
        let mut take = |name: &str| -> Result<String, String> {
            let found = arguments
                .get(index + 1)
                .filter(|next| !next.starts_with("--"))
                .ok_or_else(|| format!("{name} needs a value"))?;
            index += 2;
            Ok(found.clone())
        };
        match value {
            "--level" => {
                config.level = Some(
                    take("--level")?
                        .parse()
                        .map_err(|_| "--level counts a stored resolution level".to_string())?,
                )
            }
            "--bricks" => {
                config.bricks = take("--bricks")?
                    .parse()
                    .map_err(|_| "--bricks counts the burst".to_string())?
            }
            "--repeats" => {
                config.repeats = take("--repeats")?
                    .parse()
                    .map_err(|_| "--repeats counts the sweep".to_string())?
            }
            "--seed" => {
                config.seed = take("--seed")?
                    .parse()
                    .map_err(|_| "--seed is an unsigned integer".to_string())?
            }
            "--read" => {
                config.reads = take("--read")?
                    .split(',')
                    .map(|part| {
                        part.trim()
                            .parse()
                            .map_err(|_| "--read lists worker counts".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
            "--output" => output = Some(PathBuf::from(take("--output")?)),
            option if option.starts_with("--") => {
                return Err(format!("`{option}` is not a bench option"));
            }
            value => {
                if dataset.replace(PathBuf::from(value)).is_some() {
                    return Err("the bench opens one dataset".to_string());
                }
                index += 1;
            }
        }
    }
    let dataset = dataset.ok_or("the bench opens a dataset".to_string())?;
    if !dataset.exists() {
        return Err(format!("{} does not exist", dataset.display()));
    }
    config.dataset = dataset;
    Ok((config, output))
}

fn number(value: f64) -> String {
    format!("{value:.4}")
}

fn quantiles(out: &mut String, name: &str, quantiles: &grana_bench::Quantiles) {
    out.push_str(&format!("{name}_mean_ms = {}\n", number(quantiles.mean_ms)));
    out.push_str(&format!("{name}_p50_ms = {}\n", number(quantiles.p50_ms)));
    out.push_str(&format!("{name}_p90_ms = {}\n", number(quantiles.p90_ms)));
    out.push_str(&format!("{name}_max_ms = {}\n", number(quantiles.max_ms)));
}

fn render(report: &Report) -> String {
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
        out.push_str(&format!(
            "cache_hit_rate = {}\n",
            number(f64::from(run.cache_hit_rate))
        ));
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
