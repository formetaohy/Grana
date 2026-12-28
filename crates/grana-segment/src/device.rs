use std::any::Any;
use std::sync::OnceLock;

use burn::tensor::Device;
use burn::tensor::Tensor;
use burn::tensor::wgpu::WgpuBackend;

use crate::Result;
use crate::error::Error;

#[cfg(target_os = "macos")]
const BACKEND: WgpuBackend = WgpuBackend::Metal;
#[cfg(not(target_os = "macos"))]
const BACKEND: WgpuBackend = WgpuBackend::Vulkan;

pub(crate) fn open() -> Result<Device> {
    if let Some(report) = grana_gpu::health() {
        return Err(Error::device(report.detail));
    }
    static DEVICE: OnceLock<std::result::Result<Device, String>> = OnceLock::new();
    DEVICE
        .get_or_init(|| acquire().map_err(|error| error.to_string()))
        .clone()
        .map_err(Error::device)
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
        .graphics_api(BACKEND)
        .init()
        .map_err(|error| Error::device(format!("the graphics device cannot start: {error}")))
}
