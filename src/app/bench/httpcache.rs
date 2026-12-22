use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use grana_net::{CacheLimits, Client, Span};
use sha2::{Digest, Sha256};

use crate::app::bench::http::LocalServer;
use crate::app::bench::report::{BenchReport, BenchRun};
use crate::app::bench::suite::HttpCacheScenario;

struct FileEntry {
    relative: String,
    path: PathBuf,
    size: u64,
}

fn files(root: &Path) -> Result<Vec<FileEntry>, String> {
    fn walk(base: &Path, folder: &Path, out: &mut Vec<FileEntry>) -> Result<(), String> {
        let entries = std::fs::read_dir(folder)
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = entry.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                walk(base, &path, out)?;
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(base)
                    .map_err(|error| error.to_string())?
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push(FileEntry {
                    relative,
                    path,
                    size: metadata.len(),
                });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    out.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(out)
}

fn digest(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

fn inspect_child(executable: &Path, url: &str, cache_base: &Path) -> Result<(), String> {
    let output = Command::new(executable)
        .arg("inspect")
        .arg(url)
        .env("LOCALAPPDATA", cache_base)
        .env("APPDATA", cache_base)
        .env("XDG_CACHE_HOME", cache_base)
        .env("HOME", cache_base)
        .output()
        .map_err(|error| format!("failed to start `{}`: {error}", executable.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "`grana inspect {url}` exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn directory_bytes(root: &Path) -> (u64, u64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut count = 0u64;
    for entry in entries.flatten() {
        let metadata = match entry.metadata() {
            Ok(metadata) if metadata.is_file() => metadata,
            _ => continue,
        };
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        bytes = bytes.saturating_add(metadata.len());
        count += 1;
    }
    (bytes, count)
}

pub fn run(
    scenario: &HttpCacheScenario,
    input: &Path,
    executable: Option<&Path>,
) -> Result<BenchReport, String> {
    if !input.is_dir() {
        return Err(format!(
            "the http cache scenario {} needs a local dataset folder, not {}",
            scenario.name,
            input.display()
        ));
    }
    let all = files(input)?;
    if all.len() < 2 {
        return Err(format!(
            "the http cache scenario {} needs at least two files under {}",
            scenario.name,
            input.display()
        ));
    }
    let object = match scenario.object.as_deref() {
        Some(relative) => all
            .iter()
            .find(|entry| entry.relative == relative.trim_matches('/'))
            .ok_or_else(|| {
                format!(
                    "the http cache scenario {} names the object {relative} which is missing from {}",
                    scenario.name,
                    input.display()
                )
            })?,
        None => all
            .iter()
            .filter(|entry| entry.size >= 4 && entry.size <= 4 << 20)
            .max_by(|left, right| left.size.cmp(&right.size).then_with(|| right.relative.cmp(&left.relative)))
            .ok_or_else(|| {
                format!(
                    "the http cache scenario {} found no file between 4 bytes and 4 MiB under {}",
                    scenario.name,
                    input.display()
                )
            })?,
    };
    let object_bytes = std::fs::read(&object.path).map_err(|error| error.to_string())?;
    let object_digest = digest(&object_bytes);
    let range_len = (object.size / 4).clamp(1, 16 * 1024);
    let body_limit = scenario.body_limit.unwrap_or((object.size / 2).max(1));
    let range_limit = scenario.range_limit.unwrap_or(range_len);
    let range_count = scenario.range_count.unwrap_or(8);
    let entry_limit = scenario.entry_limit.unwrap_or(64);
    let limits = CacheLimits {
        entries: entry_limit,
        body_bytes: body_limit,
        range_bytes: range_limit,
        range_count,
    };
    let main_limits = CacheLimits {
        entries: entry_limit.max(64),
        body_bytes: body_limit.max(1 << 20),
        range_bytes: range_limit.max(1 << 20),
        range_count: range_count.max(16),
    };
    let mut report = BenchReport::new("httpcache", scenario.name.clone(), scenario.repeats);
    for repeat in 0..scenario.repeats {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!(
            "grana-bench-httpcache-{}-{nanos}-{repeat}",
            std::process::id()
        ));
        let cache_base = scratch.join("cache");
        let cache_root = cache_base.join("grana").join("http-cache");
        std::fs::create_dir_all(&cache_root).map_err(|error| error.to_string())?;
        let server = LocalServer::serve(input)?;
        let url = format!("{}/{}", server.url(), object.relative);
        let started = Instant::now();
        let errors = AtomicU64::new(0);
        let integrity = AtomicU64::new(0);
        let operations = AtomicU64::new(0);
        let mut resumed_hits = 0u64;
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for worker in 0..scenario.workers {
                let cache_root = cache_root.clone();
                let url = url.clone();
                let object_bytes = &object_bytes;
                let object_digest = &object_digest;
                let errors = &errors;
                let integrity = &integrity;
                let operations = &operations;
                handles.push(scope.spawn(move || -> u64 {
                    let client = Client::with_cache(Some(cache_root), main_limits);
                    let mut resumed = 0u64;
                    for round in 0..2 {
                        operations.fetch_add(2, Ordering::Relaxed);
                        match client.get(&url, None) {
                            Ok(Some(fetched)) => {
                                if fetched.bytes != *object_bytes
                                    || digest(&fetched.bytes) != *object_digest
                                {
                                    integrity.fetch_add(1, Ordering::Relaxed);
                                }
                                if fetched.resumed > 0 {
                                    resumed += 1;
                                }
                            }
                            Ok(None) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(_) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let span = Span::Between(0, range_len - 1);
                        match client.get(&url, Some(span)) {
                            Ok(Some(fetched)) => {
                                if fetched.bytes != object_bytes[..range_len as usize]
                                    || digest(&fetched.bytes)
                                        != digest(&object_bytes[..range_len as usize])
                                {
                                    integrity.fetch_add(1, Ordering::Relaxed);
                                }
                                if fetched.resumed > 0 {
                                    resumed += 1;
                                }
                            }
                            Ok(None) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                            Err(_) => {
                                errors.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        let _ = (worker, round);
                    }
                    resumed
                }));
            }
            for handle in handles {
                match handle.join() {
                    Ok(resumed) => resumed_hits += resumed,
                    Err(_) => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        });
        let mut cross_process_hits = 0u64;
        if let Some(executable) = executable {
            let root_url = server.url();
            let workers = scenario.workers.clamp(1, 4);
            let mut child_failures = 0u64;
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for _ in 0..workers {
                    let root_url = root_url.clone();
                    let cache_base = cache_base.clone();
                    handles.push(
                        scope.spawn(move || {
                            inspect_child(executable, &root_url, &cache_base).is_ok()
                        }),
                    );
                }
                for handle in handles {
                    if !handle.join().unwrap_or(false) {
                        child_failures += 1;
                    }
                }
            });
            operations.fetch_add(workers as u64, Ordering::Relaxed);
            if child_failures > 0 {
                errors.fetch_add(child_failures, Ordering::Relaxed);
            } else {
                let mid = server.conditional_hits();
                operations.fetch_add(1, Ordering::Relaxed);
                match inspect_child(executable, &root_url, &cache_base) {
                    Ok(()) => {
                        cross_process_hits = server.conditional_hits().saturating_sub(mid);
                    }
                    Err(_) => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        let eviction_root = scratch.join("eviction").join("grana").join("http-cache");
        std::fs::create_dir_all(&eviction_root).map_err(|error| error.to_string())?;
        let client = Client::with_cache(Some(eviction_root.clone()), limits);
        let mut evicted = 0u64;
        let mut fetched_bodies = 0u64;
        for entry in all.iter().take(scenario.objects) {
            let entry_url = format!("{}/{}", server.url(), entry.relative);
            let expected = std::fs::read(&entry.path).map_err(|error| error.to_string())?;
            operations.fetch_add(1, Ordering::Relaxed);
            match client.get(&entry_url, None) {
                Ok(Some(fetched)) => {
                    fetched_bodies += 1;
                    if fetched.bytes != expected || digest(&fetched.bytes) != digest(&expected) {
                        integrity.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(None) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        let mut fetched_ranges = 0u64;
        for index in 0..3u64 {
            let start = index * range_len;
            let end = start + range_len - 1;
            if end >= object.size {
                break;
            }
            let span = Span::Between(start, end);
            operations.fetch_add(1, Ordering::Relaxed);
            match client.get(&url, Some(span)) {
                Ok(Some(fetched)) => {
                    fetched_ranges += 1;
                    let expected = &object_bytes[start as usize..=end as usize];
                    if fetched.bytes != expected || digest(&fetched.bytes) != digest(expected) {
                        integrity.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Ok(None) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
        let body_dir = eviction_root.join("bodies");
        let range_dir = eviction_root.join("ranges");
        let (body_bytes, body_files) = directory_bytes(&body_dir);
        let (range_bytes, range_files) = directory_bytes(&range_dir);
        evicted += fetched_bodies.saturating_sub(body_files);
        evicted += fetched_ranges.saturating_sub(range_files);
        let (main_body, _) = directory_bytes(&cache_root.join("bodies"));
        let (main_range, _) = directory_bytes(&cache_root.join("ranges"));
        let bytes_over_budget = body_bytes
            .saturating_sub(body_limit)
            .saturating_add(range_bytes.saturating_sub(range_limit))
            .saturating_add(main_body.saturating_sub(main_limits.body_bytes))
            .saturating_add(main_range.saturating_sub(main_limits.range_bytes));
        if bytes_over_budget > 0 {
            integrity.fetch_add(1, Ordering::Relaxed);
        }
        let wall_ms = started.elapsed().as_secs_f64() * 1.0e3;
        let errors = errors.load(Ordering::Relaxed);
        let integrity = integrity.load(Ordering::Relaxed);
        let operations = operations.load(Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&scratch);
        let mut run = BenchRun::new(format!("run-{}", repeat + 1));
        run.lower("wall_ms", wall_ms, "ms");
        run.lower("workers", scenario.workers as f64, "instances");
        run.higher("operations", operations as f64, "ops");
        run.higher("resumed_hits", resumed_hits as f64, "ops");
        run.higher("conditional_hits", server.conditional_hits() as f64, "ops");
        run.higher("range_requests", server.range_requests() as f64, "ops");
        run.higher("cross_process_hits", cross_process_hits as f64, "ops");
        run.higher("evictions", evicted as f64, "entries");
        run.lower("errors", errors as f64, "ops");
        run.lower("integrity_failures", integrity as f64, "count");
        run.lower("bytes_over_budget", bytes_over_budget as f64, "bytes");
        run.lower(
            "cache_bytes",
            (body_bytes + range_bytes + main_body + main_range) as f64,
            "bytes",
        );
        report.push(run);
    }
    Ok(report)
}
