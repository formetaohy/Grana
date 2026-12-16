use std::sync::OnceLock;

use grana_sync::Mutex;
use std::time::{Duration, Instant};

use wgpu::{AdapterInfo, DeviceType};

pub const CAP: &str = "GRANA_GPU_BUDGET";

const REFRESH: Duration = Duration::from_millis(250);

pub fn cap() -> Option<u64> {
    static STATE: OnceLock<Option<u64>> = OnceLock::new();
    *STATE.get_or_init(|| {
        let text = std::env::var(CAP).ok()?;
        match text.trim().parse::<u64>() {
            Ok(megabytes) => Some(megabytes.max(64) << 20),
            Err(error) => {
                grana_log::alert!(
                    "grana: {CAP}={text:?} is not a number of megabytes and is ignored: {error}"
                );
                None
            }
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    vendor: u32,
    device: u32,
    local: u64,
    shared: u64,
    integrated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pool {
    local: u64,
    non_local: u64,
}

impl Memory {
    pub fn local(self) -> u64 {
        self.local
    }

    pub fn shared(self) -> u64 {
        self.shared
    }

    pub fn integrated(self) -> bool {
        self.integrated
    }

    pub fn pool(self) -> Pool {
        budget(self.vendor, self.device).unwrap_or(Pool {
            local: self.local,
            non_local: self.shared,
        })
    }

    pub fn usage(self) -> Option<Pool> {
        usage(self.vendor, self.device)
    }

    pub fn refresh(self) {
        invalidate(self.vendor, self.device);
    }

    pub(crate) fn headroom(self) -> Option<u64> {
        if self.vendor == 0 {
            return None;
        }
        let [budget, usage] = video(self.vendor, self.device)?;
        let local = budget.local.saturating_sub(usage.local);
        if self.integrated {
            Some(local.saturating_add(budget.non_local.saturating_sub(usage.non_local)))
        } else {
            Some(local)
        }
    }

    #[cfg(test)]
    pub(crate) fn synthetic(local: u64, shared: u64, integrated: bool) -> Self {
        Self {
            vendor: 0,
            device: 0,
            local,
            shared,
            integrated,
        }
    }

    pub(crate) fn of(info: &AdapterInfo) -> Option<Self> {
        let (local, shared) = inventory(info.vendor, info.device)?;
        Some(Self {
            vendor: info.vendor,
            device: info.device,
            local,
            shared,
            integrated: matches!(
                info.device_type,
                DeviceType::IntegratedGpu | DeviceType::Cpu
            ),
        })
    }
}

impl Pool {
    pub fn local(self) -> u64 {
        self.local
    }

    pub fn non_local(self) -> u64 {
        self.non_local
    }
}

#[cfg(windows)]
fn adapters(
    vendor: u32,
    device: u32,
) -> Option<Vec<windows::Win32::Graphics::Dxgi::IDXGIAdapter1>> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
    };
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut chosen = Vec::new();
    let mut index = 0;
    loop {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(_) => return None,
        };
        index += 1;
        let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || description.VendorId != vendor
            || description.DeviceId != device
        {
            continue;
        }
        chosen.push(adapter);
    }
    Some(chosen)
}

#[cfg(windows)]
fn inventory(vendor: u32, device: u32) -> Option<(u64, u64)> {
    let mut chosen: Option<(u64, u64)> = None;
    for adapter in &adapters(vendor, device)? {
        let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let pair = (
            description.DedicatedVideoMemory as u64,
            description.SharedSystemMemory as u64,
        );
        if chosen.is_none_or(|held| pair.0 > held.0) {
            chosen = Some(pair);
        }
    }
    chosen
}

#[cfg(windows)]
struct VideoReading {
    key: (u32, u32),
    at: Instant,
    pools: Option<[Pool; 2]>,
}

#[cfg(windows)]
static CACHE: Mutex<Option<VideoReading>> = Mutex::new(None);

#[cfg(windows)]
fn invalidate(vendor: u32, device: u32) {
    if vendor == 0 {
        return;
    }
    let mut cached = CACHE.lock_or_reset(|cached| *cached = None);
    if cached
        .as_ref()
        .is_some_and(|reading| reading.key == (vendor, device))
    {
        *cached = None;
    }
}

#[cfg(not(windows))]
fn invalidate(_: u32, _: u32) {}

#[cfg(windows)]
fn video(vendor: u32, device: u32) -> Option<[Pool; 2]> {
    let key = (vendor, device);
    {
        let cached = CACHE.lock_or_reset(|cached| *cached = None);
        if let Some(reading) = cached.as_ref()
            && reading.key == key
            && reading.at.elapsed() < REFRESH
        {
            return reading.pools;
        }
    }
    let pools = measure(vendor, device);
    let mut cached = CACHE.lock_or_reset(|cached| *cached = None);
    *cached = Some(VideoReading {
        key,
        at: Instant::now(),
        pools,
    });
    pools
}

#[cfg(windows)]
fn measure(vendor: u32, device: u32) -> Option<[Pool; 2]> {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
        DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
    };
    use windows::core::Interface;
    let mut chosen: Option<[Pool; 2]> = None;
    for adapter in &adapters(vendor, device)? {
        let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else {
            continue;
        };
        let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        if unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local) }
            .is_err()
        {
            continue;
        }
        let mut non_local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        let shared = unsafe {
            adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut non_local)
        }
        .is_ok();
        let budget = Pool {
            local: local.Budget,
            non_local: if shared { non_local.Budget } else { 0 },
        };
        let usage = Pool {
            local: local.CurrentUsage,
            non_local: if shared { non_local.CurrentUsage } else { 0 },
        };
        if budget.local == 0 {
            continue;
        }
        if chosen.is_none_or(|held| budget.local > held[0].local) {
            chosen = Some([budget, usage]);
        }
    }
    chosen
}

#[cfg(windows)]
fn budget(vendor: u32, device: u32) -> Option<Pool> {
    video(vendor, device).map(|held| held[0])
}

#[cfg(windows)]
fn usage(vendor: u32, device: u32) -> Option<Pool> {
    video(vendor, device).map(|held| held[1])
}

#[cfg(not(windows))]
fn inventory(_: u32, _: u32) -> Option<(u64, u64)> {
    None
}

#[cfg(not(windows))]
fn budget(_: u32, _: u32) -> Option<Pool> {
    None
}

#[cfg(not(windows))]
fn usage(_: u32, _: u32) -> Option<Pool> {
    None
}
