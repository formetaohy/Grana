use std::path::Path;
use std::time::Instant;

use grana_store::{DiskCache, DiskEntry};

use crate::app::bench::report::{BenchReport, BenchRun};
use crate::app::bench::suite::CacheScenario;

struct Totals {
    operations: usize,
    saves: usize,
    loads: usize,
    hits: usize,
    misses: usize,
    errors: usize,
    integrity_failures: usize,
}

pub fn run(scenario: &CacheScenario) -> Result<BenchReport, String> {
    if scenario.entries == 0 || scenario.payload_bytes == 0 || scenario.workers == 0 {
        return Err(
            "the cache scenario needs positive entries, payload bytes and workers".to_string(),
        );
    }
    if scenario.repeats == 0 {
        return Err("the cache scenario needs at least one repeat".to_string());
    }
    let workers = scenario.workers;
    let payload_bytes = scenario.payload_bytes;
    let entries = scenario.entries;
    let default_budget = (payload_bytes as u64)
        .saturating_mul(entries as u64)
        .saturating_mul(workers as u64)
        .saturating_div(2)
        .max(payload_bytes as u64);
    let budget = scenario.budget_bytes.unwrap_or(default_budget);
    if budget == 0 {
        return Err("the cache scenario needs a positive byte budget".to_string());
    }
    let retain = scenario.retain_bytes.unwrap_or(budget / 2);
    if retain > budget {
        return Err("the cache scenario retains more bytes than its budget".to_string());
    }
    let mut report = BenchReport::new("cache", scenario.name.clone(), scenario.repeats);
    for repeat in 0..scenario.repeats {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "grana-bench-cache-{}-{nanos}-{repeat}",
            std::process::id()
        ));
        let started = Instant::now();
        let mut workers_done = Vec::with_capacity(workers);
        std::thread::scope(|scope| -> Result<(), String> {
            let mut handles = Vec::with_capacity(workers);
            for worker in 0..workers {
                let root = root.clone();
                handles.push(scope.spawn(move || {
                    run_worker(&root, worker, entries, payload_bytes, budget, retain)
                }));
            }
            for handle in handles {
                let totals = handle
                    .join()
                    .map_err(|_| "a cache benchmark worker panicked".to_string())??;
                workers_done.push(totals);
            }
            Ok(())
        })?;
        let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
        let mut totals = Totals {
            operations: 0,
            saves: 0,
            loads: 0,
            hits: 0,
            misses: 0,
            errors: 0,
            integrity_failures: 0,
        };
        for done in workers_done {
            totals.operations += done.operations;
            totals.saves += done.saves;
            totals.loads += done.loads;
            totals.hits += done.hits;
            totals.misses += done.misses;
            totals.errors += done.errors;
            totals.integrity_failures += done.integrity_failures;
        }
        let on_disk = scan_bytes(&root)?;
        let bytes_over_budget = on_disk.saturating_sub(budget);
        if bytes_over_budget > 0 {
            totals.integrity_failures += 1;
        }
        let freed = DiskCache::clear(&root)
            .map_err(|error| format!("failed to clear the cache benchmark: {error}"))?;
        if freed != on_disk {
            totals.integrity_failures += 1;
        }
        let _ = std::fs::remove_dir_all(&root);
        let mut run = BenchRun::new(format!("run-{}", repeat + 1));
        run.lower("wall_ms", wall_ms, "ms");
        run.lower("workers", workers as f64, "threads");
        run.higher("operations", totals.operations as f64, "ops");
        run.higher(
            "ops_per_sec",
            totals.operations as f64 / wall_ms.max(1.0e-6) * 1.0e3,
            "ops/s",
        );
        run.higher("saves", totals.saves as f64, "ops");
        run.higher("loads", totals.loads as f64, "ops");
        run.higher("hits", totals.hits as f64, "ops");
        run.lower("misses", totals.misses as f64, "ops");
        run.lower("errors", totals.errors as f64, "ops");
        run.lower(
            "integrity_failures",
            totals.integrity_failures as f64,
            "count",
        );
        run.lower("bytes_over_budget", bytes_over_budget as f64, "bytes");
        run.lower("cache_bytes", on_disk as f64, "bytes");
        report.push(run);
    }
    Ok(report)
}

fn run_worker(
    root: &Path,
    worker: usize,
    entries: usize,
    payload_bytes: usize,
    budget: u64,
    retain: u64,
) -> Result<Totals, String> {
    let cache = DiskCache::open(root, budget, retain)
        .map_err(|error| format!("failed to open a cache benchmark instance: {error}"))?;
    let mut totals = Totals {
        operations: 0,
        saves: 0,
        loads: 0,
        hits: 0,
        misses: 0,
        errors: 0,
        integrity_failures: 0,
    };
    for index in 0..entries {
        let entry = DiskEntry::new(format!("worker-{worker}"), format!("entry-{index}"));
        let payload = vec![((worker * 31 + index) % 251) as u8; payload_bytes];
        totals.operations += 1;
        match cache.save(&entry, &payload) {
            Ok(()) => totals.saves += 1,
            Err(_) => {
                totals.errors += 1;
                continue;
            }
        }
        totals.operations += 1;
        match cache.load(&entry) {
            Some(loaded) => {
                totals.loads += 1;
                if loaded == payload {
                    totals.hits += 1;
                } else {
                    totals.integrity_failures += 1;
                }
            }
            None => {
                totals.loads += 1;
                totals.misses += 1;
            }
        }
    }
    Ok(totals)
}

fn scan_bytes(root: &Path) -> Result<u64, String> {
    fn walk(path: &Path, total: &mut u64) -> Result<(), String> {
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("failed to scan {}: {error}", path.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let metadata = entry.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                walk(&entry.path(), total)?;
            } else if metadata.is_file() {
                *total = total.saturating_add(metadata.len());
            }
        }
        Ok(())
    }
    let mut total = 0;
    walk(root, &mut total)?;
    Ok(total)
}
