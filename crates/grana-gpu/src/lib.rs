mod attribution;
mod buffer;
mod command;
mod device;
pub mod layout;
mod ledger;
mod memory;
mod pipeline;
mod readback;
mod scope;
mod system;
mod table;
mod transfer;

pub use attribution::attributed;

pub(crate) const REQUIRED_FEATURES: wgpu::Features = wgpu::Features::TEXTURE_BINDING_ARRAY
    .union(wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING)
    .union(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM)
    .union(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);

pub(crate) const OPTIONAL_FEATURES: wgpu::Features = wgpu::Features::PIPELINE_CACHE
    .union(wgpu::Features::TIMESTAMP_QUERY)
    .union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    .union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES);

pub use buffer::storage as storage_buffer;
pub use command::{InstanceCommands, MultiDraw};
pub use device::{
    Gpu, Graphics, HEADLESS_FORMAT, Headless, Lost, LostKind, LostReport, health, persist,
    pressure, relieve,
};
pub use ledger::{Claim, Consumer, Ledger, PressureReport};
pub use memory::{CAP, Memory, Pool, cap};
pub use pipeline::Pipelines;
pub use readback::{Poll, Readback, Watchdog, drain, drain_with};
pub use scope::scoped;
pub use system::physical_memory;
pub use table::Table;
pub use transfer::{Counters, INFLIGHT_STAGING_BYTES, Transfer};
