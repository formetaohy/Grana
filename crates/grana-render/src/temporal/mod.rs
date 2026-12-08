mod history;
mod resolve;

use grana_gpu::layout::texel;
use wgpu::ShaderStages;

pub(crate) use history::{HISTORY_BYTES, History, MEAN_FORMAT, STATISTICS_FORMAT};
pub(crate) use resolve::{Resolve, State};

pub(crate) const APERTURE_PHASE: u32 = 8;

pub(crate) fn statistics_layout(
    binding: u32,
    visibility: ShaderStages,
) -> wgpu::BindGroupLayoutEntry {
    texel(binding, visibility)
}
