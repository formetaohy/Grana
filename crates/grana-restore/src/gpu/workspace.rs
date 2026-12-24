use wgpu::{BindGroup, Device, Queue};

use super::Params;
use super::schedule::Tap;
use crate::gpu::pipeline::Pipelines;

pub(crate) struct Workspace {
    pub dims: [u32; 3],
    pub kernel: [u32; 3],
    pub groups: [BindGroup; 2],
    pub uniforms: wgpu::Buffer,
    pub taps: wgpu::Buffer,
    pub flat_taps: wgpu::Buffer,
    pub measured: wgpu::Buffer,
    pub estimate: [wgpu::Buffer; 2],
    pub staging: wgpu::Buffer,
    voxels: u64,
}

impl Workspace {
    pub(crate) fn new(
        device: &Device,
        queue: &Queue,
        pipelines: &Pipelines,
        dims: [u32; 3],
        kernel: [u32; 3],
        taps: &[f32],
        flat: &[Tap],
    ) -> Result<Self, String> {
        match grana_gpu::scoped(device, || {
            Self::allocate(device, queue, pipelines, dims, kernel, taps, flat)
        }) {
            Ok(outcome) => outcome,
            Err(wgpu::Error::OutOfMemory { .. }) => Err(
                "the deconvolution ran out of graphics memory while allocating its workspace"
                    .to_string(),
            ),
            Err(error) => Err(format!("the deconvolution workspace was rejected: {error}")),
        }
    }

    fn allocate(
        device: &Device,
        queue: &Queue,
        pipelines: &Pipelines,
        dims: [u32; 3],
        kernel: [u32; 3],
        taps: &[f32],
        flat: &[Tap],
    ) -> Result<Self, String> {
        let limits = device.limits();
        let cap = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let held = |label: &str, size: u64| -> Result<wgpu::Buffer, String> {
            if size > cap {
                return Err(format!(
                    "the deconvolution buffer {label} needs {size} bytes, beyond the device limit of {cap} bytes"
                ));
            }
            Ok(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }))
        };
        let voxels = u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2]);
        if voxels * 4 > cap {
            return Err(format!(
                "the deconvolution staging buffer needs {} bytes, beyond the device limit of {cap} bytes",
                voxels * 4
            ));
        }
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.restore.params"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let taps_buffer = held("grana.restore.taps", (taps.len() as u64 * 4).max(16))?;
        let flat_bytes = ((kernel[0] as u64 * kernel[1] as u64 * kernel[2] as u64)
            * size_of::<Tap>() as u64)
            .max(16);
        let flat_buffer = held("grana.restore.flat_taps", flat_bytes)?;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.restore.staging"),
            size: voxels * 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let volume = |label: &str| held(label, voxels * 4);
        let measured = volume("grana.restore.measured")?;
        let ratio = volume("grana.restore.ratio")?;
        let estimate = [
            volume("grana.restore.estimate")?,
            volume("grana.restore.estimate")?,
        ];
        let groups = [0usize, 1].map(|swap| {
            let entries = [
                uniforms.as_entire_binding(),
                taps_buffer.as_entire_binding(),
                measured.as_entire_binding(),
                estimate[swap].as_entire_binding(),
                estimate[1 - swap].as_entire_binding(),
                ratio.as_entire_binding(),
                flat_buffer.as_entire_binding(),
            ];
            let entries = entries
                .into_iter()
                .enumerate()
                .map(|(index, resource)| wgpu::BindGroupEntry {
                    binding: index as u32,
                    resource,
                })
                .collect::<Vec<_>>();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("grana.restore.group"),
                layout: &pipelines.layout,
                entries: &entries,
            })
        });
        queue.write_buffer(&taps_buffer, 0, bytemuck::cast_slice(taps));
        if !flat.is_empty() {
            queue.write_buffer(&flat_buffer, 0, bytemuck::cast_slice(flat));
        }
        Ok(Self {
            dims,
            kernel,
            groups,
            uniforms,
            taps: taps_buffer,
            flat_taps: flat_buffer,
            measured,
            estimate,
            staging,
            voxels,
        })
    }

    pub(crate) fn group(&self, current: usize) -> &BindGroup {
        &self.groups[current]
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.voxels * 4
    }

    pub(crate) fn fits_taps(&self, bytes: u64) -> bool {
        self.taps.size() >= bytes.max(16)
    }

    pub(crate) fn write_source(&self, queue: &Queue, values: &[f32]) {
        queue.write_buffer(&self.measured, 0, bytemuck::cast_slice(values));
    }

    pub(crate) fn write_params(&self, queue: &Queue, params: &Params) {
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(params));
    }
}
