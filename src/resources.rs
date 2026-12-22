use crate::Error;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limits {
    pub gpu: Option<u64>,
    pub memory: Option<u64>,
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
    grana_base::log::memory::meter().bytes
}

pub(crate) fn evict_decode() -> u64 {
    let freed = grana_format::zarr::clear_decode_cache();
    if freed > 0 {
        grana_artifact::metric::observe_evicted(freed);
    }
    freed
}

pub(crate) fn report(limits: Limits) -> bool {
    let metrics = grana_artifact::metric::Metrics::capture();
    let peak_memory = metrics.peak_memory_bytes();
    let peak_gpu = metrics.peak_gpu_bytes();
    let over_memory = limits.memory.is_some_and(|budget| peak_memory > budget);
    let over_gpu = limits.gpu.is_some_and(|budget| peak_gpu > budget);
    if over_memory {
        grana_base::alert!(
            "warn memory peak {peak_memory} bytes exceeds --memory-budget {} bytes; raise --memory-budget or lower --jobs, then rerun with --resume",
            limits.memory.unwrap_or(0)
        );
    }
    if over_gpu {
        grana_base::alert!(
            "warn gpu peak {peak_gpu} bytes exceeds --gpu-budget {} bytes; raise --gpu-budget or lower --jobs, then rerun with --resume",
            limits.gpu.unwrap_or(0)
        );
    }
    over_memory || over_gpu
}
