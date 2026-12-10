use std::sync::OnceLock;

use burn::tensor::Device;
use burn::tensor::wgpu::WgpuBackend;

use crate::Result;
use crate::error::Error;

static DEVICE: OnceLock<Device> = OnceLock::new();

pub(crate) fn open() -> Result<Device> {
    if let Some(report) = grana_gpu::health() {
        return Err(Error::device(report.detail));
    }
    if let Some(device) = DEVICE.get() {
        return Ok(device.clone());
    }
    let device = acquire()?;
    Ok(DEVICE.get_or_init(|| device).clone())
}

fn acquire() -> Result<Device> {
    Device::wgpu_options()
        .graphics_api(WgpuBackend::Vulkan)
        .init()
        .map_err(|error| Error::device(format!("the graphics device cannot start: {error}")))
}
