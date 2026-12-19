use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use grana_plugin_api::{Capability, Digest, Failure, Manifest};

pub use grana_plugin_api::{MeasureRow as MeasureData, SpotData};
use thiserror::Error;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

mod abi {
    wasmtime::component::bindgen!({
        path: "../grana-plugin-api/wit/plugin.wit",
        world: "plugin",
    });

    pub(super) use grana::plugin::types::{MeasureData, SpotData};
}

const TICK: Duration = Duration::from_millis(10);
const DEADLINE_TICKS: u64 = 1_000;
const PERMITTED: [&str; 3] = ["wasi:cli/", "wasi:io/", "wasi:clocks/"];

#[derive(Debug, Error)]
pub enum HostError {
    #[error("the plugin {name} does not declare the {capability} capability")]
    NotCapable {
        name: String,
        capability: &'static str,
    },
    #[error("the plugin {name} refused: {message}")]
    Guest { name: String, message: String },
    #[error("the plugin {name} exhausted its fuel")]
    Exhausted { name: String },
    #[error("the plugin {name} ran past its deadline")]
    Deadline { name: String },
    #[error("the plugin {name} was stopped: {detail}")]
    Stopped { name: String, detail: String },
    #[error("the plugin {name} produced invalid output: {detail}")]
    InvalidOutput { name: String, detail: String },
    #[error("the plugin {name} was given invalid parameters: {detail}")]
    InvalidParameters { name: String, detail: String },
    #[error("the plugin {name} is not installed")]
    Missing { name: String },
    #[error("the plugin {name} digest {found} does not match the pinned {expected}")]
    Digest {
        name: String,
        found: Digest,
        expected: Digest,
    },
    #[error("the plugin {name} failed to load: {detail}")]
    Load { name: String, detail: String },
    #[error("the plugin {name} imports {import}, which the sandbox does not provide")]
    Forbidden { name: String, import: String },
    #[error("the plugin engine is unavailable: {detail}")]
    Engine { detail: String },
}

impl HostError {
    pub fn failure(self) -> Failure {
        match self {
            Self::Guest { message, .. } => Failure::Guest(message),
            Self::Exhausted { name } | Self::Deadline { name } => {
                Failure::Stopped(format!("the plugin {name} stopped early"))
            }
            Self::NotCapable { .. }
            | Self::Stopped { .. }
            | Self::InvalidOutput { .. }
            | Self::InvalidParameters { .. }
            | Self::Missing { .. }
            | Self::Digest { .. }
            | Self::Load { .. }
            | Self::Forbidden { .. }
            | Self::Engine { .. } => Failure::Refused(self.to_string()),
        }
    }
}

pub struct Plugin {
    manifest: Manifest,
    digest: Digest,
    bytes: Vec<u8>,
    component: OnceLock<Result<Component, String>>,
}

struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
}

impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

fn engine() -> Result<&'static Engine, HostError> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        config.wasm_component_model(true);
        config.cranelift_nan_canonicalization(true);
        Engine::new(&config).map_err(|error| error.to_string())
    });
    engine.as_ref().map_err(|detail| HostError::Engine {
        detail: detail.clone(),
    })
}

fn ticker(engine: &'static Engine) {
    static TICKER: OnceLock<()> = OnceLock::new();
    TICKER.get_or_init(|| {
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(TICK);
                engine.increment_epoch();
            }
        });
    });
}

fn linker() -> Result<&'static Linker<Ctx>, HostError> {
    static LINKER: OnceLock<Result<Linker<Ctx>, String>> = OnceLock::new();
    let linker = LINKER.get_or_init(|| {
        let engine = engine().map_err(|error| error.to_string())?;
        let mut linker = Linker::<Ctx>::new(engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(|error| error.to_string())?;
        Ok(linker)
    });
    linker.as_ref().map_err(|detail| HostError::Engine {
        detail: detail.clone(),
    })
}

impl Plugin {
    pub fn new(manifest: Manifest, bytes: Vec<u8>) -> Self {
        let digest = Digest::of(&bytes);
        Self {
            manifest,
            digest,
            bytes,
            component: OnceLock::new(),
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn digest(&self) -> Digest {
        self.digest
    }

    pub fn pinned(&self, expected: Digest) -> Result<(), HostError> {
        if self.digest == expected {
            return Ok(());
        }
        Err(HostError::Digest {
            name: self.manifest.name.clone(),
            found: self.digest,
            expected,
        })
    }

    fn component(&self) -> Result<&Component, HostError> {
        let engine = engine()?;
        let component = self.component.get_or_init(|| {
            let component =
                Component::new(engine, self.bytes.as_slice()).map_err(|error| error.to_string())?;
            for (import, _) in component.component_type().imports(engine) {
                if !permitted(import) {
                    return Err(format!("it imports {import}"));
                }
            }
            let exports: Vec<String> = component
                .component_type()
                .exports(engine)
                .map(|(name, _)| name.to_string())
                .collect();
            let declared = [
                (self.manifest.capabilities.channel, "channel"),
                (self.manifest.capabilities.transform, "transform"),
                (self.manifest.capabilities.measure, "measure"),
            ];
            for (enabled, capability) in declared {
                let interface = format!("grana:plugin/{capability}");
                let exported = exports
                    .iter()
                    .any(|name| name.split('@').next() == Some(interface.as_str()));
                if enabled && !exported {
                    return Err(format!(
                        "the module exports no {capability} interface required by its manifest"
                    ));
                }
            }
            Ok(component)
        });
        let component = component.as_ref().map_err(|detail| HostError::Load {
            name: self.manifest.name.clone(),
            detail: detail.clone(),
        })?;
        for (import, _) in component.component_type().imports(engine) {
            if !permitted(import) {
                return Err(HostError::Forbidden {
                    name: self.manifest.name.clone(),
                    import: import.to_string(),
                });
            }
        }
        Ok(component)
    }

    fn store(&self) -> Result<Store<Ctx>, HostError> {
        let engine = engine()?;
        ticker(engine);
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.manifest.limits.memory_bytes as usize)
            .build();
        let ctx = Ctx {
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::default(),
            limits,
        };
        let mut store = Store::new(engine, ctx);
        store
            .set_fuel(self.manifest.limits.fuel)
            .map_err(|error| self.stopped(error.to_string()))?;
        store.set_epoch_deadline(DEADLINE_TICKS);
        store.limiter(|state| &mut state.limits);
        Ok(store)
    }

    fn stopped(&self, detail: String) -> HostError {
        HostError::Stopped {
            name: self.manifest.name.clone(),
            detail,
        }
    }

    fn trap(&self, error: wasmtime::Error) -> HostError {
        match error.downcast_ref::<wasmtime::Trap>() {
            Some(wasmtime::Trap::OutOfFuel) => HostError::Exhausted {
                name: self.manifest.name.clone(),
            },
            Some(wasmtime::Trap::Interrupt) => HostError::Deadline {
                name: self.manifest.name.clone(),
            },
            _ => self.stopped(error.to_string()),
        }
    }

    pub fn resolve(&self, capability: Capability, params: &[f32]) -> Result<Vec<f32>, HostError> {
        let (capable, label) = match capability {
            Capability::Channel => (self.manifest.capabilities.channel, "channel"),
            Capability::Transform => (self.manifest.capabilities.transform, "transform"),
            Capability::Measure => (self.manifest.capabilities.measure, "measure"),
        };
        if !capable {
            return Err(HostError::NotCapable {
                name: self.manifest.name.clone(),
                capability: label,
            });
        }
        self.parameters(capability, params)
    }

    fn parameters(&self, capability: Capability, params: &[f32]) -> Result<Vec<f32>, HostError> {
        self.manifest
            .resolve(capability, params)
            .map_err(|detail| HostError::InvalidParameters {
                name: self.manifest.name.clone(),
                detail,
            })
    }

    fn guest<T>(&self, outcome: Result<T, String>) -> Result<T, HostError> {
        outcome.map_err(|message| HostError::Guest {
            name: self.manifest.name.clone(),
            message,
        })
    }

    fn invalid(&self, detail: String) -> HostError {
        HostError::InvalidOutput {
            name: self.manifest.name.clone(),
            detail,
        }
    }

    fn instance(&self, store: &mut Store<Ctx>) -> Result<abi::Plugin, HostError> {
        let component = self.component()?.clone();
        abi::Plugin::instantiate(&mut *store, &component, linker()?)
            .map_err(|error| self.trap(error))
    }

    pub fn validate(&self) -> Result<(), HostError> {
        self.component()?;
        let mut store = self.store()?;
        self.instance(&mut store)?;
        Ok(())
    }

    pub fn process_channel(&self, values: &[f32], params: &[f32]) -> Result<Vec<f32>, HostError> {
        if !self.manifest.capabilities.channel {
            return Err(HostError::NotCapable {
                name: self.manifest.name.clone(),
                capability: "channel",
            });
        }
        let params = self.parameters(Capability::Channel, params)?;
        let mut store = self.store()?;
        let instance = self.instance(&mut store)?;
        let out = self.guest(
            instance
                .grana_plugin_channel()
                .call_process(&mut store, values, &params)
                .map_err(|error| self.trap(error))?,
        )?;
        if out.len() != values.len() {
            return Err(self.invalid(format!(
                "it returned {} values for {} inputs",
                out.len(),
                values.len()
            )));
        }
        for (value, source) in out.iter().zip(values) {
            if source.is_finite() && !value.is_finite() {
                return Err(self.invalid("it returned a non-finite value".to_string()));
            }
        }
        Ok(out)
    }

    pub fn transform(
        &self,
        spots: &[SpotData],
        params: &[f32],
    ) -> Result<Vec<SpotData>, HostError> {
        if !self.manifest.capabilities.transform {
            return Err(HostError::NotCapable {
                name: self.manifest.name.clone(),
                capability: "transform",
            });
        }
        let params = self.parameters(Capability::Transform, params)?;
        let input: Vec<abi::SpotData> = spots.iter().map(spot).collect();
        let mut store = self.store()?;
        let instance = self.instance(&mut store)?;
        let out = self.guest(
            instance
                .grana_plugin_transform()
                .call_transform(&mut store, &input, &params)
                .map_err(|error| self.trap(error))?,
        )?;
        let source_frame: HashMap<u64, u32> =
            spots.iter().map(|spot| (spot.id, spot.frame)).collect();
        let mut seen: HashSet<u64> = HashSet::new();
        let mut moved = Vec::with_capacity(out.len());
        for spot in out {
            let Some(frame) = source_frame.get(&spot.id) else {
                return Err(self.invalid(format!("it returned the unknown spot {}", spot.id)));
            };
            if *frame != spot.frame {
                return Err(self.invalid(format!("it moved the spot {} to another frame", spot.id)));
            }
            if !seen.insert(spot.id) {
                return Err(self.invalid(format!("it returned the spot {} twice", spot.id)));
            }
            if !spot.position.0.is_finite()
                || !spot.position.1.is_finite()
                || !spot.position.2.is_finite()
                || !spot.radius.is_finite()
                || spot.radius <= 0.0
            {
                return Err(self.invalid(format!(
                    "it returned a spot {} without a finite position and radius",
                    spot.id
                )));
            }
            moved.push(SpotData {
                id: spot.id,
                frame: spot.frame,
                position: [spot.position.0, spot.position.1, spot.position.2],
                radius: spot.radius,
            });
        }
        Ok(moved)
    }

    pub fn measure(&self, rows: &[MeasureData], params: &[f32]) -> Result<Vec<f32>, HostError> {
        if !self.manifest.capabilities.measure {
            return Err(HostError::NotCapable {
                name: self.manifest.name.clone(),
                capability: "measure",
            });
        }
        let params = self.parameters(Capability::Measure, params)?;
        let input: Vec<abi::MeasureData> = rows.iter().map(row).collect();
        let mut store = self.store()?;
        let instance = self.instance(&mut store)?;
        let out = self.guest(
            instance
                .grana_plugin_measure()
                .call_measure(&mut store, &input, &params)
                .map_err(|error| self.trap(error))?,
        )?;
        if out.len() != rows.len() {
            return Err(self.invalid(format!(
                "it measured {} rows for {} inputs",
                out.len(),
                rows.len()
            )));
        }
        if out.iter().any(|value| !value.is_finite()) {
            return Err(self.invalid("it measured a non-finite value".to_string()));
        }
        Ok(out)
    }
}

fn permitted(import: &str) -> bool {
    let name = import.split('@').next().unwrap_or(import);
    name == "grana:plugin/types" || PERMITTED.iter().any(|prefix| name.starts_with(prefix))
}

fn spot(held: &SpotData) -> abi::SpotData {
    abi::SpotData {
        id: held.id,
        frame: held.frame,
        position: (held.position[0], held.position[1], held.position[2]),
        radius: held.radius,
    }
}

fn row(held: &MeasureData) -> abi::MeasureData {
    abi::MeasureData {
        id: held.id,
        frame: held.frame,
        position: (held.position[0], held.position[1], held.position[2]),
        volume: held.volume,
    }
}
