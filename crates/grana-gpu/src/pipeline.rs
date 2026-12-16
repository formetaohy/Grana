use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wgpu::{Backend, Device, PipelineCache, PipelineCacheDescriptor};

const MAXIMUM_BYTES: u64 = 64 << 20;

#[derive(Clone)]
pub struct Pipelines {
    inner: Arc<Inner>,
}

struct Inner {
    cache: Option<PipelineCache>,
    path: Option<PathBuf>,
}

impl Pipelines {
    pub fn new(device: &Device) -> Self {
        let info = device.adapter_info();
        let path =
            grana_dir::cache().map(|dir| cache_path(&dir, info.backend, info.vendor, info.device));
        let cache = device
            .features()
            .contains(wgpu::Features::PIPELINE_CACHE)
            .then(|| {
                let data = path.as_ref().and_then(|path| read(path));
                unsafe {
                    device.create_pipeline_cache(&PipelineCacheDescriptor {
                        label: Some("grana.pipeline.cache"),
                        data: data.as_deref(),
                        fallback: true,
                    })
                }
            });
        Self {
            inner: Arc::new(Inner { cache, path }),
        }
    }

    pub fn cache(&self) -> Option<&PipelineCache> {
        self.inner.cache.as_ref()
    }

    pub fn persist(&self) {
        self.inner.persist();
    }
}

impl Inner {
    fn persist(&self) {
        let Some(cache) = self.cache.as_ref() else {
            return;
        };
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let Some(data) = cache.get_data() else {
            return;
        };
        if data.is_empty() {
            return;
        }
        let Some(parent) = path.parent() else {
            return;
        };
        if let Err(error) = fs::create_dir_all(parent) {
            grana_log::error!(target: "grana::gpu", %error, "failed to create the pipeline cache directory");
            return;
        }
        let temporary = path.with_extension("tmp");
        if let Err(error) = fs::write(&temporary, &data) {
            grana_log::error!(target: "grana::gpu", %error, "failed to write the pipeline cache");
            return;
        }
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            grana_log::error!(target: "grana::gpu", %error, "failed to persist the pipeline cache");
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.persist();
    }
}

fn cache_path(cache: &Path, backend: Backend, vendor: u32, device: u32) -> PathBuf {
    let backend = match backend {
        Backend::Vulkan => "vulkan",
        Backend::Metal => "metal",
        Backend::Dx12 => "dx12",
        Backend::Gl => "gl",
        Backend::BrowserWebGpu => "webgpu",
        Backend::Noop => "noop",
    };
    cache
        .join("pipeline")
        .join(format!("{backend}-{vendor:08x}-{device:08x}"))
        .join("cache.bin")
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::metadata(path).ok()?;
    if metadata.len() == 0 || metadata.len() > MAXIMUM_BYTES {
        return None;
    }
    fs::read(path).ok()
}

#[cfg(test)]
mod tests {
    use super::cache_path;
    use std::path::Path;
    use wgpu::Backend;

    #[test]
    fn pipeline_caches_are_scoped_to_their_adapter() {
        let base = Path::new("cache");
        let nvidia = cache_path(base, Backend::Vulkan, 0x10de, 0x2f04);
        let amd = cache_path(base, Backend::Vulkan, 0x1002, 0x13c0);
        let intel = cache_path(base, Backend::Vulkan, 0x8086, 0x7d55);
        let dx12 = cache_path(base, Backend::Dx12, 0x10de, 0x2f04);
        assert_ne!(nvidia, amd);
        assert_ne!(nvidia, intel);
        assert_ne!(amd, intel);
        assert_ne!(nvidia, dx12);
    }
}
