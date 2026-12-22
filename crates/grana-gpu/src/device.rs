use std::sync::{Arc, OnceLock};

use grana_base::sync::{Mutex, MutexGuard, Poisoned};

use wgpu::{
    Adapter, Backends, Device, DeviceDescriptor, ExperimentalFeatures, Instance,
    InstanceDescriptor, MemoryHints, PowerPreference, Queue, RequestAdapterOptions, TextureFormat,
    Trace,
};

use crate::OPTIONAL_FEATURES;
use crate::Pipelines;
use crate::REQUIRED_FEATURES;

pub const HEADLESS_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

#[cfg(target_os = "macos")]
const BACKEND: Backends = Backends::METAL;
#[cfg(not(target_os = "macos"))]
const BACKEND: Backends = Backends::VULKAN;

struct Graphics {
    adapter: Adapter,
    device: Device,
    queue: Queue,
    lost: Lost,
    pipelines: Pipelines,
}

pub struct Headless {
    pub device: Device,
    pub queue: Queue,
    graphics: Arc<Graphics>,
}

#[derive(Clone, Debug)]
pub struct GpuAdapter {
    name: String,
    backend: String,
    vendor: u32,
    device: u32,
    kind: String,
    supported: bool,
}

impl GpuAdapter {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn backend(&self) -> &str {
        &self.backend
    }

    pub fn vendor(&self) -> u32 {
        self.vendor
    }

    pub fn device(&self) -> u32 {
        self.device
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn supported(&self) -> bool {
        self.supported
    }
}

pub fn adapters() -> Vec<GpuAdapter> {
    let adapters = pollster::block_on(instance().enumerate_adapters(BACKEND));
    adapters
        .into_iter()
        .map(|adapter| {
            let info = adapter.get_info();
            GpuAdapter {
                name: info.name,
                backend: format!("{:?}", info.backend),
                vendor: info.vendor,
                device: info.device,
                kind: format!("{:?}", info.device_type),
                supported: adapter.features().contains(REQUIRED_FEATURES),
            }
        })
        .collect()
}

pub fn adapter_filter() -> Option<String> {
    std::env::var("GRANA_GPU_ADAPTER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LostKind {
    Lost,
    Destroyed,
    OutOfMemory,
    Internal,
    Validation,
}

#[derive(Clone, Debug)]
pub struct LostReport {
    pub kind: LostKind,
    pub detail: String,
}

#[derive(Clone, Default)]
pub struct Lost(Arc<Mutex<LostState>>);

#[derive(Default)]
struct LostState {
    report: Option<LostReport>,
}

fn shared() -> Lost {
    static SHARED: OnceLock<Lost> = OnceLock::new();
    SHARED.get_or_init(Lost::default).clone()
}

fn poisoned(state: &mut LostState) {
    let detail = "the device health lock was poisoned by a panicked holder".to_string();
    *state = LostState {
        report: Some(LostReport {
            kind: LostKind::Lost,
            detail: detail.clone(),
        }),
    };
    grana_base::alert!(
        "the graphics device health lock was poisoned; the device is treated as lost"
    );
}

impl Lost {
    fn watch(device: &Device) -> Self {
        let lost = shared();
        let held = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            held.record(
                match reason {
                    wgpu::DeviceLostReason::Destroyed => LostKind::Destroyed,
                    wgpu::DeviceLostReason::Unknown => LostKind::Lost,
                },
                format!(
                    "the graphics device was lost ({reason:?}) and cannot be recreated: {message}"
                ),
            );
        });
        let held = lost.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            if held.reason().is_some() {
                return;
            }
            match error {
                wgpu::Error::OutOfMemory { .. } => held.record(
                    LostKind::OutOfMemory,
                    format!("the graphics device ran out of memory: {error}"),
                ),
                wgpu::Error::Internal { .. } => held.record(
                    LostKind::Internal,
                    format!("the graphics device driver reported an internal failure: {error}"),
                ),
                wgpu::Error::Validation { .. } => held.record(
                    LostKind::Validation,
                    format!("the graphics device rejected a command: {error}"),
                ),
            }
        }));
        lost
    }

    fn record(&self, kind: LostKind, detail: String) {
        let mut state = self.0.lock_or_reset(poisoned);
        if state.report.is_some() {
            return;
        }
        grana_base::error!(target: "grana::gpu", kind = ?kind, %detail, "the graphics device was lost");
        state.report = Some(LostReport { kind, detail });
    }

    pub fn reason(&self) -> Option<LostReport> {
        self.0.lock_or_reset(poisoned).report.clone()
    }
}

impl Graphics {
    fn description(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} {}", info.name, info.backend)
    }
}

impl Headless {
    pub fn shared() -> Result<Self, String> {
        let graphics = open()?;
        Ok(Self {
            device: graphics.device.clone(),
            queue: graphics.queue.clone(),
            graphics,
        })
    }

    pub fn description(&self) -> String {
        self.graphics.description()
    }

    pub fn format(&self) -> TextureFormat {
        HEADLESS_FORMAT
    }

    pub fn lost(&self) -> Option<LostReport> {
        self.graphics.lost.reason()
    }

    pub fn lost_handle(&self) -> &Lost {
        &self.graphics.lost
    }

    pub fn pipelines(&self) -> &Pipelines {
        &self.graphics.pipelines
    }
}

fn held() -> Result<MutexGuard<'static, Option<Arc<Graphics>>>, Poisoned> {
    static HELD: OnceLock<Mutex<Option<Arc<Graphics>>>> = OnceLock::new();
    HELD.get_or_init(|| Mutex::new(None)).lock()
}

pub fn persist() {
    let graphics = match held() {
        Ok(held) => held.as_ref().map(Arc::clone),
        Err(error) => {
            grana_base::alert!("the shared graphics device lock failed: {error}");
            None
        }
    };
    if let Some(graphics) = graphics {
        graphics.pipelines.persist();
    }
}

fn open() -> Result<Arc<Graphics>, String> {
    {
        let held =
            held().map_err(|_| "the shared graphics device lock was poisoned".to_string())?;
        if let Some(graphics) = held.as_ref() {
            return Ok(Arc::clone(graphics));
        }
    }
    let graphics = acquire()?;
    let opened = Arc::new(graphics);
    let mut held =
        held().map_err(|_| "the shared graphics device lock was poisoned".to_string())?;
    if let Some(existing) = held.as_ref() {
        return Ok(Arc::clone(existing));
    }
    *held = Some(Arc::clone(&opened));
    Ok(opened)
}

fn acquire() -> Result<Graphics, String> {
    request(instance()).map_err(|detail| format!("no graphics adapter is available ({detail})"))
}

fn instance() -> &'static Instance {
    static INSTANCE: OnceLock<Instance> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        Instance::new(InstanceDescriptor {
            backends: BACKEND,
            ..InstanceDescriptor::new_without_display_handle()
        })
    })
}

pub fn health() -> Option<LostReport> {
    shared().reason()
}

pub fn allocated_bytes(device: &Device) -> Option<u64> {
    device
        .generate_allocator_report()
        .map(|report| report.total_allocated_bytes)
}

fn request(instance: &Instance) -> Result<Graphics, String> {
    let options = RequestAdapterOptions {
        power_preference: PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    };
    let requested = std::env::var("GRANA_GPU_ADAPTER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let adapter = if let Some(wanted) = requested {
        let needle = wanted.to_ascii_lowercase();
        let adapters = pollster::block_on(instance.enumerate_adapters(BACKEND));
        adapters
            .into_iter()
            .find(|adapter| {
                let info = adapter.get_info();
                let name = info.name.to_ascii_lowercase();
                let short = format!("{:x}:{:x}", info.vendor, info.device);
                let padded = format!("{:04x}:{:04x}", info.vendor, info.device);
                name.contains(&needle) || short == needle || padded == needle
            })
            .ok_or_else(|| format!("no graphics adapter matches \"{wanted}\""))?
    } else {
        pollster::block_on(instance.request_adapter(&options))
            .map_err(|_| "no graphics adapter is available".to_string())?
    };
    let offered = adapter.features();
    if !offered.contains(REQUIRED_FEATURES) {
        return Err("the graphics adapter cannot stream packed volume bricks".to_string());
    }
    let features = REQUIRED_FEATURES | (offered & OPTIONAL_FEATURES);
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("grana"),
        required_features: features,
        required_limits: adapter.limits(),
        experimental_features: ExperimentalFeatures::disabled(),
        memory_hints: MemoryHints::MemoryUsage,
        trace: Trace::Off,
    }))
    .map_err(|error| format!("failed to create a graphics device: {error}"))?;
    let info = adapter.get_info();
    grana_base::info!(
        target: "grana::gpu",
        adapter = %info.name,
        backend = ?info.backend,
        cache = features.contains(wgpu::Features::PIPELINE_CACHE),
        "graphics device ready"
    );
    let lost = Lost::watch(&device);
    let pipelines = Pipelines::new(&device);
    Ok(Graphics {
        adapter,
        device,
        queue,
        lost,
        pipelines,
    })
}
