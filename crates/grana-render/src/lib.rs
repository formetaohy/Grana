mod ao;
mod atlas;
mod brick;
mod budget;
mod clear;
mod culling;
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

pub use budget::{Demand, FrameBudget, splat_budget, target_bytes, texture_budget};
pub use detail::{Detail, LevelDemand, Residency, count, demanded, fitted, residency};
pub use fragment::{Fragment, fit as fragment_fit};
pub use image::{
    Pixels, bytes as picture_bytes, stride as picture_stride, target as picture_target,
};
pub use label::{LABEL_LIMIT, Label, Labels, label_capacity, label_span};
pub use mesh::SurfaceInfo;
pub use pick::PickId;
pub use profile::{Phase, Profile};
pub use renderer::{Cadence, Delivery, Frame, FrameInfo, Placement, Renderer, Requests, ViewInfo};
pub use residual::Refinement;
pub use schema::{
    ChannelRow, Digest, Layer, LayerKey, Overlay, SceneFrame, Style, Versions, overlay_digest,
};
pub use splat::{
    SPLAT_LEVELS, Splat, SplatChunk, SplatGeometry, SplatLevel, SplatStyle, Splats, splat_bytes,
};
pub use statistics::Statistics;
pub use streams::Streams;

#[derive(Clone, Copy, Debug, Default)]
pub struct SampledLevel {
    pub demanded: u32,
    pub touched: u32,
    pub overlap: u32,
    pub fallback: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Sampled {
    pub levels: Vec<SampledLevel>,
    pub total: SampledLevel,
}
pub use table::Coverage as PaletteCoverage;
