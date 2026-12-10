use std::any::Any;
use std::sync::OnceLock;

use burn::tensor::Device;
use burn::tensor::Tensor;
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

pub(crate) fn dead(device: &Device) -> bool {
    let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Tensor::<1>::ones([1], device).try_into_vec_as::<f32>()
    }));
    !matches!(probe, Ok(Ok(_)))
}

pub(crate) fn describe(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "a panic carried no message".to_string()
    }
}

fn acquire() -> Result<Device> {
    Device::wgpu_options()
        .graphics_api(WgpuBackend::Vulkan)
        .init()
        .map_err(|error| Error::device(format!("the graphics device cannot start: {error}")))
}
