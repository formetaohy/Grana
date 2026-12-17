use std::sync::{Arc, OnceLock};

use grana_sync::{Mutex, MutexGuard, Poisoned};

use wgpu::{
    Adapter, Backends, CurrentSurfaceTexture, Device, DeviceDescriptor, ExperimentalFeatures,
    Instance, InstanceDescriptor, MemoryHints, PowerPreference, PresentMode, Queue,
    RequestAdapterOptions, Surface, SurfaceColorSpace, SurfaceConfiguration, SurfaceTarget,
    TextureFormat, TextureUsages, Trace,
};

use crate::Consumer;
use crate::OPTIONAL_FEATURES;
use crate::Pipelines;
use crate::REQUIRED_FEATURES;
use crate::attribution;
use crate::ledger::{Ledger, PressureReport};
use crate::memory::Memory;

pub const HEADLESS_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

const BACKEND_ORDER: &[Backends] = &[Backends::VULKAN];

pub struct Graphics {
    instance: Instance,
    adapter: Adapter,
    device: Device,
    queue: Queue,
    memory: Memory,
    ledger: Arc<Ledger>,
    lost: Lost,
    pipelines: Pipelines,
}

pub struct Gpu {
    pub surface: Surface<'static>,
    pub device: Device,
    pub queue: Queue,
    pub config: SurfaceConfiguration,
    pub adapter: String,
    graphics: Arc<Graphics>,
}

pub struct Headless {
    pub device: Device,
    pub queue: Queue,
    graphics: Arc<Graphics>,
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

struct LostState {
    report: Option<LostReport>,
    pressure: [Option<String>; 4],
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for LostState {
    fn default() -> Self {
        Self {
            report: None,
            pressure: std::array::from_fn(|_| None),
            wake: None,
        }
    }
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
        pressure: std::array::from_fn(|_| Some(detail.clone())),
        wake: None,
    };
    grana_log::alert!(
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
                wgpu::Error::OutOfMemory { .. } => held.press(
                    attribution::current(),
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

    pub fn wake_with(&self, wake: impl Fn() + Send + Sync + 'static) {
        let mut state = self.0.lock_or_reset(poisoned);
        state.wake = Some(Arc::new(wake));
    }

    fn press(&self, consumer: Option<Consumer>, detail: String) {
        let wake = {
            let mut state = self.0.lock_or_reset(poisoned);
            if state.report.is_some() {
                return;
            }
            match consumer {
                Some(consumer) => {
                    grana_log::error!(
                        target: "grana::gpu",
                        consumer = ?consumer,
                        %detail,
                        "the graphics device is out of memory"
                    );
                    let slot = &mut state.pressure[consumer.slot()];
                    if slot.is_none() {
                        *slot = Some(detail);
                    }
                }
                None => {
                    grana_log::error!(
                        target: "grana::gpu",
                        consumer = "unattributed",
                        %detail,
                        "the graphics device is out of memory"
                    );
                    for consumer in Consumer::ALL {
                        let slot = &mut state.pressure[consumer.slot()];
                        if slot.is_none() {
                            *slot = Some(detail.clone());
                        }
                    }
                }
            }
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    fn pressured(&self, consumer: Consumer) -> bool {
        self.0.lock_or_reset(poisoned).pressure[consumer.slot()].is_some()
    }

    fn relieve(&self, consumer: Consumer) -> Option<PressureReport> {
        self.0.lock_or_reset(poisoned).pressure[consumer.slot()]
            .take()
            .map(|detail| PressureReport { consumer, detail })
    }

    fn record(&self, kind: LostKind, detail: String) {
        let wake = {
            let mut state = self.0.lock_or_reset(poisoned);
            if state.report.is_some() {
                return;
            }
            grana_log::error!(target: "grana::gpu", kind = ?kind, %detail, "the graphics device was lost");
            state.report = Some(LostReport { kind, detail });
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    pub fn reason(&self) -> Option<LostReport> {
        self.0.lock_or_reset(poisoned).report.clone()
    }
}

impl Graphics {
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    pub(crate) fn adapter(&self) -> &Adapter {
        &self.adapter
    }

    pub fn backend(&self) -> wgpu::Backend {
        self.adapter.get_info().backend
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn ledger(&self) -> &Arc<Ledger> {
        &self.ledger
    }

    pub fn lost(&self) -> Option<LostReport> {
        self.lost.reason()
    }

    pub fn lost_handle(&self) -> &Lost {
        &self.lost
    }

    pub fn pipelines(&self) -> &Pipelines {
        &self.pipelines
    }

    pub fn description(&self) -> String {
        let info = self.adapter.get_info();
        format!("{} · {:?}", info.name, info.backend)
    }
}

impl Headless {
    pub fn shared() -> Result<Self, String> {
        let graphics = open(None)?;
        Ok(Self {
            device: graphics.device.clone(),
            queue: graphics.queue.clone(),
            graphics,
        })
    }

    pub fn graphics(&self) -> &Graphics {
        &self.graphics
    }

    pub fn format(&self) -> TextureFormat {
        HEADLESS_FORMAT
    }

    pub fn memory(&self) -> &Memory {
        self.graphics.memory()
    }

    pub fn ledger(&self) -> &Arc<Ledger> {
        self.graphics.ledger()
    }

    pub fn lost(&self) -> Option<LostReport> {
        self.graphics.lost()
    }

    pub fn lost_handle(&self) -> &Lost {
        self.graphics.lost_handle()
    }

    pub fn pipelines(&self) -> &Pipelines {
        self.graphics.pipelines()
    }
}

impl Gpu {
    pub fn new<W>(window: W, size: [u32; 2]) -> Result<Self, String>
    where
        W: Into<SurfaceTarget<'static>> + Clone,
    {
        let surface = instance().create_surface(window).map_err(|error| {
            format!("no graphics adapter can render grana (the window surface cannot be created: {error})")
        })?;
        let graphics = open(Some(&surface))
            .map_err(|detail| format!("no graphics adapter can render grana ({detail})"))?;
        Self::configure(graphics, surface, size)
    }

    fn configure(
        graphics: Arc<Graphics>,
        surface: Surface<'static>,
        size: [u32; 2],
    ) -> Result<Self, String> {
        let description = graphics.description();
        grana_log::out!("grana: using {description}");
        let capabilities = surface.get_capabilities(graphics.adapter());
        let Some(format) = capabilities
            .formats
            .iter()
            .copied()
            .find(|format| !format.is_srgb())
        else {
            return Err(format!(
                "the window surface offers no linear colour format for display space bytes ({:?})",
                capabilities.formats
            ));
        };
        let config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: SurfaceColorSpace::Auto,
            width: size[0].max(1),
            height: size[1].max(1),
            present_mode: PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: capabilities.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&graphics.device, &config);
        Ok(Self {
            surface,
            device: graphics.device.clone(),
            queue: graphics.queue.clone(),
            config,
            adapter: description,
            graphics,
        })
    }

    pub fn graphics(&self) -> &Graphics {
        &self.graphics
    }

    pub fn format(&self) -> TextureFormat {
        self.config.format
    }

    pub fn memory(&self) -> &Memory {
        self.graphics.memory()
    }

    pub fn ledger(&self) -> &Arc<Ledger> {
        self.graphics.ledger()
    }

    pub fn lost(&self) -> Option<LostReport> {
        self.graphics.lost()
    }

    pub fn lost_handle(&self) -> &Lost {
        self.graphics.lost_handle()
    }

    pub fn pipelines(&self) -> &Pipelines {
        self.graphics.pipelines()
    }

    pub fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        self.config.width = size[0];
        self.config.height = size[1];
        self.surface.configure(&self.device, &self.config);
    }

    pub fn pace(&mut self, paced: bool) {
        let mode = match paced {
            true => PresentMode::Fifo,
            false => PresentMode::AutoNoVsync,
        };
        if self.config.present_mode == mode {
            return;
        }
        self.config.present_mode = mode;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn acquire(&mut self) -> Option<wgpu::SurfaceTexture> {
        match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) => Some(frame),
            CurrentSurfaceTexture::Suboptimal(frame) => Some(frame),
            CurrentSurfaceTexture::Outdated | CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                None
            }
            CurrentSurfaceTexture::Timeout
            | CurrentSurfaceTexture::Occluded
            | CurrentSurfaceTexture::Validation => None,
        }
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
            grana_log::alert!("the shared graphics device lock failed: {error}");
            None
        }
    };
    if let Some(graphics) = graphics {
        graphics.pipelines().persist();
    }
}

fn open(surface: Option<&Surface<'static>>) -> Result<Arc<Graphics>, String> {
    {
        let held =
            held().map_err(|_| "the shared graphics device lock was poisoned".to_string())?;
        if let Some(graphics) = held.as_ref() {
            if let Some(surface) = surface
                && !graphics.adapter.is_surface_supported(surface)
            {
                return Err(
                    "the shared graphics adapter cannot present to this window; the process already holds a device without surface support"
                        .to_string(),
                );
            }
            return Ok(Arc::clone(graphics));
        }
    }
    let graphics = acquire(surface)?;
    let opened = Arc::new(graphics);
    let mut held =
        held().map_err(|_| "the shared graphics device lock was poisoned".to_string())?;
    if let Some(existing) = held.as_ref() {
        return Ok(Arc::clone(existing));
    }
    *held = Some(Arc::clone(&opened));
    Ok(opened)
}

fn acquire(surface: Option<&Surface<'static>>) -> Result<Graphics, String> {
    request(instance(), surface)
        .map_err(|detail| format!("no graphics adapter is available ({detail})"))
}

fn instance() -> &'static Instance {
    static INSTANCE: OnceLock<Instance> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        Instance::new(InstanceDescriptor {
            backends: BACKEND_ORDER[0],
            ..InstanceDescriptor::new_without_display_handle()
        })
    })
}

pub fn health() -> Option<LostReport> {
    shared().reason()
}

pub fn pressure(consumer: Consumer) -> bool {
    shared().pressured(consumer)
}

pub fn relieve(consumer: Consumer) -> Option<PressureReport> {
    shared().relieve(consumer)
}

fn request(instance: &Instance, surface: Option<&Surface<'static>>) -> Result<Graphics, String> {
    let options = RequestAdapterOptions {
        power_preference: PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: surface,
        apply_limit_buckets: false,
    };
    let requested = std::env::var("GRANA_GPU_ADAPTER")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let adapter = if let Some(wanted) = requested {
        let needle = wanted.to_ascii_lowercase();
        let adapters = pollster::block_on(instance.enumerate_adapters(BACKEND_ORDER[0]));
        adapters
            .into_iter()
            .find(|adapter| {
                let info = adapter.get_info();
                let name = info.name.to_ascii_lowercase();
                let short = format!("{:x}:{:x}", info.vendor, info.device);
                let padded = format!("{:04x}:{:04x}", info.vendor, info.device);
                (name.contains(&needle) || short == needle || padded == needle)
                    && surface.is_none_or(|surface| adapter.is_surface_supported(surface))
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
    let memory = Memory::of(&info).ok_or_else(|| {
        "the graphics adapter reports no graphics memory inventory; grana cannot size its texture budget".to_string()
    })?;
    grana_log::info!(
        target: "grana::gpu",
        adapter = %info.name,
        backend = ?info.backend,
        cache = features.contains(wgpu::Features::PIPELINE_CACHE),
        "graphics device ready"
    );
    let lost = Lost::watch(&device);
    let ledger = Ledger::of(&memory);
    let pipelines = Pipelines::new(&device);
    Ok(Graphics {
        instance: instance.clone(),
        adapter,
        device,
        queue,
        memory,
        ledger,
        lost,
        pipelines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_is_isolated_per_consumer_and_reports_its_source() {
        let lost = Lost::default();
        lost.press(
            Some(Consumer::Export),
            "the export ran out of memory".to_string(),
        );
        assert!(lost.pressured(Consumer::Export));
        assert!(!lost.pressured(Consumer::Render));
        assert!(!lost.pressured(Consumer::Inference));
        assert!(!lost.pressured(Consumer::Restore));
        let report = lost
            .relieve(Consumer::Export)
            .expect("the export pressure is attributed to the export");
        assert_eq!(report.consumer, Consumer::Export);
        assert_eq!(report.detail, "the export ran out of memory");
        assert!(!lost.pressured(Consumer::Export));
        assert!(lost.relieve(Consumer::Export).is_none());
    }

    #[test]
    fn unattributed_pressure_falls_back_to_every_consumer() {
        let lost = Lost::default();
        lost.press(None, "an unknown operation ran out of memory".to_string());
        for consumer in Consumer::ALL {
            assert!(lost.pressured(consumer));
            assert!(lost.relieve(consumer).is_some());
        }
    }
}
