mod ao;
mod atlas;
mod book;
mod brick;
mod budget;
mod clear;
mod culling;
mod demand;
mod detail;
mod fragment;
mod frame;
mod image;
mod label;
mod layout;
mod mesh;
mod noise;
mod occupancy;
mod oit;
mod oit_resolve;
mod overlay;
mod sobol;

mod lane;
mod pick;
mod planner;
mod present;
mod profile;
mod renderer;
mod reserve;
mod residual;
mod schema;
mod section;
mod shader;
mod shadow;
mod slots;
mod splat;
mod statistics;
mod streams;
mod surface;
mod table;
mod target;
mod temporal;
mod volume;
mod wavefront;
mod window;

pub use budget::{Demand, FrameBudget, splat_budget};
pub use detail::{Detail, LevelDemand, Residency, count, demanded, fitted, residency};
pub use image::{
    Pixels, bytes as picture_bytes, stride as picture_stride, target as picture_target,
};
pub use label::{LABEL_LIMIT, Label, Labels, label_span};
pub use lane::RAY_SLOTS;
pub use mesh::SurfaceInfo;
pub use pick::PickId;
pub use profile::{Phase, Profile};
pub use renderer::{
    Cadence, Delivery, Frame, FrameInfo, FrameParts, Placement, Renderer, Requests, SlotId,
    ViewInfo,
};
pub use residual::Refinement;
pub use schema::{
    ChannelRow, ChannelRowParts, Digest, Layer, LayerKey, Overlay, SceneFrame, Style, Versions,
    overlay_digest,
};
pub use splat::{
    SPLAT_LEVELS, Splat, SplatChunk, SplatGeometry, SplatLevel, SplatStyle, Splats, splat_bytes,
};
pub use statistics::Statistics;
pub use streams::Streams;

#[derive(Clone, Copy, Debug, Default)]
pub struct SampledLevel {
    pub(crate) demanded: u32,
    pub(crate) touched: u32,
    pub(crate) overlap: u32,
    pub(crate) fallback: u32,
}

impl SampledLevel {
    pub fn demanded(&self) -> u32 {
        self.demanded
    }

    pub fn touched(&self) -> u32 {
        self.touched
    }

    pub fn overlap(&self) -> u32 {
        self.overlap
    }

    pub fn fallback(&self) -> u32 {
        self.fallback
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sampled {
    pub(crate) levels: Vec<SampledLevel>,
    pub(crate) total: SampledLevel,
}

impl Sampled {
    pub fn levels(&self) -> &[SampledLevel] {
        &self.levels
    }

    pub fn total(&self) -> &SampledLevel {
        &self.total
    }
}
