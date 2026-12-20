use grana_event::Stream;

use crate::Error;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limits {
    pub gpu: Option<u64>,
    pub memory: Option<u64>,
    pub jobs: Option<usize>,
}

pub(crate) fn mib_bytes(
    value: Option<u64>,
    flag: &str,
    hint: &'static str,
) -> Result<Option<u64>, Error> {
    match value {
        None => Ok(None),
        Some(0) => Err(Error::invalid_hint(
            format!("{flag} must be a positive whole number of MiB"),
            hint,
        )),
        Some(mib) if mib > (u64::MAX >> 20) => Err(Error::invalid_hint(
            format!("{flag} is too large to express in bytes"),
            hint,
        )),
        Some(mib) => Ok(Some(mib << 20)),
    }
}

pub(crate) fn job_limit(
    value: Option<usize>,
    max: usize,
    flag: &str,
    hint: &'static str,
) -> Result<Option<usize>, Error> {
    match value {
        None => Ok(None),
        Some(0) => Err(Error::invalid_hint(
            format!("{flag} must be a positive whole number"),
            hint,
        )),
        Some(count) if count > max => Err(Error::invalid_hint(
            format!("{flag} must lie between 1 and {max}"),
            hint,
        )),
        Some(count) => Ok(Some(count)),
    }
}

pub(crate) fn live_memory() -> u64 {
    grana_log::memory::meter().bytes
}

pub(crate) fn evict_decode(stream: &mut Stream, reason: &str) -> u64 {
    let freed = grana_format::zarr::clear_decode_cache();
    if freed > 0 {
        grana_metric::observe_evicted(freed);
        stream.emit(
            "budget",
            format!("action=evict cache=decode freed_bytes={freed} reason={reason}"),
        );
    }
    freed
}

pub(crate) fn report(stream: &mut Stream, limits: Limits, retries: u64) -> bool {
    let metrics = grana_metric::Metrics::capture();
    let peak_memory = metrics.peak_memory_bytes();
    let peak_gpu = metrics.peak_gpu_bytes();
    let over_memory = limits.memory.is_some_and(|budget| peak_memory > budget);
    let over_gpu = limits.gpu.is_some_and(|budget| peak_gpu > budget);
    let mut detail = format!(
        "peak_memory_bytes={peak_memory} budget_bytes={} over_budget={over_memory} peak_gpu_bytes={peak_gpu} gpu_budget_bytes={} over_gpu={over_gpu} jobs={} retries={} evicted_bytes={}",
        limits.memory.unwrap_or(0),
        limits.gpu.unwrap_or(0),
        limits.jobs.unwrap_or(0),
        metrics.retries().max(retries),
        metrics.evicted_bytes(),
    );
    if over_memory || over_gpu {
        detail.push_str(
            " hint=lower --jobs or raise --budget/--memory-budget, then rerun with --resume to continue from verified checkpoints",
        );
    }
    stream.emit("memory", detail);
    over_memory || over_gpu
}
