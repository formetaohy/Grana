use grana_exec::Cancel;
use grana_gpu::layout::{storage, uniform};
use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, CommandEncoder, ComputePipeline, Device,
    Queue, ShaderStages,
};

use super::BLOCK;
use crate::{JointGrid, JointView};

pub(crate) const PARAMS_BYTES: u64 = 208;
const CANCELLED: &str = "the multi-view deconvolution was cancelled";

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    view_dims: [u32; 4],
    shared_dims: [u32; 4],
    kernel_dims: [u32; 4],
    padded: [u32; 4],
    origin: [f32; 4],
    shared_step: [f32; 4],
    view_step: [f32; 4],
    forward: [[f32; 4]; 3],
    inverse: [[f32; 4]; 3],
}

struct Pipelines {
    layout: BindGroupLayout,
    resample_to_view: ComputePipeline,
    resample_back: ComputePipeline,
    resample_cover: ComputePipeline,
    zero_numerator: ComputePipeline,
    update: ComputePipeline,
    pad_projected: ComputePipeline,
    pad_ratio: ComputePipeline,
    blur: ComputePipeline,
    correct: ComputePipeline,
}

impl Pipelines {
    fn new(device: &Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grana.restore.joint"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shader/joint.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grana.restore.joint.layout"),
            entries: &[
                uniform(0, ShaderStages::COMPUTE),
                storage(1, ShaderStages::COMPUTE, true),
                storage(2, ShaderStages::COMPUTE, true),
                storage(3, ShaderStages::COMPUTE, false),
                storage(4, ShaderStages::COMPUTE, false),
                storage(5, ShaderStages::COMPUTE, false),
                storage(6, ShaderStages::COMPUTE, false),
                storage(7, ShaderStages::COMPUTE, false),
                storage(8, ShaderStages::COMPUTE, false),
                storage(9, ShaderStages::COMPUTE, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grana.restore.joint.pipeline"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label: &str, entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            layout,
            resample_to_view: pipeline("grana.restore.joint.to_view", "resample_to_view"),
            resample_back: pipeline("grana.restore.joint.back", "resample_back"),
            resample_cover: pipeline("grana.restore.joint.cover", "resample_cover"),
            zero_numerator: pipeline("grana.restore.joint.zero", "zero_numerator"),
            update: pipeline("grana.restore.joint.update", "update"),
            pad_projected: pipeline("grana.restore.joint.pad.projected", "pad_projected"),
            pad_ratio: pipeline("grana.restore.joint.pad.ratio", "pad_ratio"),
            blur: pipeline("grana.restore.joint.blur", "blur"),
            correct: pipeline("grana.restore.joint.correct", "correct"),
        }
    }
}

struct ViewWorkspace {
    group: BindGroup,
    dims: [u32; 3],
    padded: [u32; 3],
}

pub(crate) struct JointWorkspace {
    pipelines: Pipelines,
    views: Vec<ViewWorkspace>,
    estimate: Buffer,
    staging: Buffer,
    shared_dims: [u32; 3],
}

impl JointWorkspace {
    pub(crate) fn new(
        device: &Device,
        queue: &Queue,
        shared: &JointGrid,
        initial: &[f32],
        views: &[JointView<'_>],
        tikhonov: f32,
    ) -> Result<Self, String> {
        let limits = device.limits();
        let cap = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let pipelines = Pipelines::new(device);
        let shared_voxels = voxels_of(shared.dims);
        let storage = |label: &str, bytes: u64| -> Result<Buffer, String> {
            if bytes > cap {
                return Err(format!(
                    "the multi-view deconvolution buffer {label} needs {bytes} bytes, beyond the device limit of {cap} bytes"
                ));
            }
            Ok(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: bytes,
                usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }))
        };
        let estimate = storage("grana.restore.joint.estimate", shared_voxels * 4)?;
        let numerator = storage("grana.restore.joint.numerator", shared_voxels * 4)?;
        let denominator = storage("grana.restore.joint.denominator", shared_voxels * 4)?;
        queue.write_buffer(&estimate, 0, bytemuck::cast_slice(initial));
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grana.restore.joint.staging"),
            size: shared_voxels * 4,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if shared_voxels * 4 > cap {
            return Err(format!(
                "the multi-view deconvolution staging buffer needs {} bytes, beyond the device limit of {cap} bytes",
                shared_voxels * 4
            ));
        }
        let mut workspaces = Vec::with_capacity(views.len());
        for view in views {
            let voxels = voxels_of(view.dims);
            let padded = [
                view.dims[0] + view.kernel_dims[0] - 1,
                view.dims[1] + view.kernel_dims[1] - 1,
                view.dims[2] + view.kernel_dims[2] - 1,
            ];
            let stride = padded[0] + BLOCK;
            let padded_bytes = u64::from(stride) * u64::from(padded[1]) * u64::from(padded[2]) * 4;
            let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("grana.restore.joint.params"),
                size: PARAMS_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let params = Params {
                view_dims: [view.dims[0], view.dims[1], view.dims[2], 0],
                shared_dims: [shared.dims[0], shared.dims[1], shared.dims[2], 0],
                kernel_dims: [
                    view.kernel_dims[0],
                    view.kernel_dims[1],
                    view.kernel_dims[2],
                    0,
                ],
                padded: [padded[0], padded[1], padded[2], stride],
                origin: [
                    shared.origin[0],
                    shared.origin[1],
                    shared.origin[2],
                    tikhonov,
                ],
                shared_step: [shared.spacing[0], shared.spacing[1], shared.spacing[2], 0.0],
                view_step: [view.spacing[0], view.spacing[1], view.spacing[2], 0.0],
                forward: rows(view.forward, view.forward_offset),
                inverse: rows(view.inverse, view.inverse_offset),
            };
            queue.write_buffer(&params_buffer, 0, bytemuck::bytes_of(&params));
            let taps = storage(
                "grana.restore.joint.taps",
                (view.kernel.len() as u64 * 4).max(16),
            )?;
            queue.write_buffer(&taps, 0, bytemuck::cast_slice(view.kernel));
            let measured = storage("grana.restore.joint.measured", voxels * 4)?;
            queue.write_buffer(&measured, 0, bytemuck::cast_slice(view.measured));
            let projected = storage("grana.restore.joint.projected", voxels * 4)?;
            let blurred = storage("grana.restore.joint.blurred", voxels * 4)?;
            let corrected = storage("grana.restore.joint.corrected", voxels * 4)?;
            let padded_values = storage("grana.restore.joint.padded", padded_bytes)?;
            let buffers = [
                params_buffer.as_entire_binding(),
                taps.as_entire_binding(),
                measured.as_entire_binding(),
                projected.as_entire_binding(),
                blurred.as_entire_binding(),
                corrected.as_entire_binding(),
                padded_values.as_entire_binding(),
                estimate.as_entire_binding(),
                numerator.as_entire_binding(),
                denominator.as_entire_binding(),
            ];
            let entries = buffers
                .into_iter()
                .enumerate()
                .map(|(index, resource)| wgpu::BindGroupEntry {
                    binding: index as u32,
                    resource,
                })
                .collect::<Vec<_>>();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("grana.restore.joint.group"),
                layout: &pipelines.layout,
                entries: &entries,
            });
            workspaces.push(ViewWorkspace {
                group,
                dims: view.dims,
                padded,
            });
        }
        Ok(Self {
            pipelines,
            views: workspaces,
            estimate,
            staging,
            shared_dims: shared.dims,
        })
    }

    pub(crate) fn run(
        &self,
        device: &Device,
        queue: &Queue,
        iterations: u32,
        cancel: &Cancel,
    ) -> Result<Vec<f32>, String> {
        let cover_groups = dispatch_of(self.shared_dims);
        let mut encoder = new_encoder(device);
        for view in &self.views {
            dispatch(
                &mut encoder,
                &self.pipelines.resample_cover,
                &view.group,
                cover_groups,
            );
        }
        submit_and_wait(queue, device, encoder)?;
        for _ in 0..iterations {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let mut encoder = new_encoder(device);
            let first = &self.views[0];
            dispatch(
                &mut encoder,
                &self.pipelines.zero_numerator,
                &first.group,
                cover_groups,
            );
            for view in &self.views {
                dispatch(
                    &mut encoder,
                    &self.pipelines.resample_to_view,
                    &view.group,
                    dispatch_of(view.dims),
                );
                dispatch(
                    &mut encoder,
                    &self.pipelines.pad_projected,
                    &view.group,
                    dispatch_of(view.padded),
                );
                dispatch(
                    &mut encoder,
                    &self.pipelines.blur,
                    &view.group,
                    blur_dispatch(view.dims),
                );
                dispatch(
                    &mut encoder,
                    &self.pipelines.pad_ratio,
                    &view.group,
                    dispatch_of(view.padded),
                );
                dispatch(
                    &mut encoder,
                    &self.pipelines.correct,
                    &view.group,
                    blur_dispatch(view.dims),
                );
                dispatch(
                    &mut encoder,
                    &self.pipelines.resample_back,
                    &view.group,
                    cover_groups,
                );
            }
            dispatch(
                &mut encoder,
                &self.pipelines.update,
                &first.group,
                cover_groups,
            );
            submit_and_wait(queue, device, encoder)?;
        }
        let bytes = voxels_of(self.shared_dims) * 4;
        let mut encoder = new_encoder(device);
        encoder.copy_buffer_to_buffer(&self.estimate, 0, &self.staging, 0, bytes);
        let submitted = queue.submit([encoder.finish()]);
        let slice = self.staging.slice(..bytes);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        grana_gpu::drain(device, Some(submitted))?;
        match receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                return Err(format!(
                    "the graphics device dropped the multi-view staging buffer: {error}"
                ));
            }
            Err(_) => return Err("the multi-view mapping reported no result".to_string()),
        }
        let Ok(range) = slice.get_mapped_range() else {
            return Err("the graphics device dropped the mapped multi-view buffer".to_string());
        };
        let values = bytemuck::cast_slice::<u8, f32>(&range).to_vec();
        drop(range);
        self.staging.unmap();
        if values
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err("the multi-view deconvolution diverged".to_string());
        }
        Ok(values)
    }
}

fn new_encoder(device: &Device) -> CommandEncoder {
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("grana.restore.joint"),
    })
}

fn submit_and_wait(queue: &Queue, device: &Device, encoder: CommandEncoder) -> Result<(), String> {
    let submitted = queue.submit([encoder.finish()]);
    grana_gpu::drain(device, Some(submitted))
}

fn dispatch(
    encoder: &mut CommandEncoder,
    pipeline: &ComputePipeline,
    group: &BindGroup,
    groups: [u32; 3],
) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("grana.restore.joint.pass"),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

fn dispatch_of(dims: [u32; 3]) -> [u32; 3] {
    [
        dims[0].div_ceil(8),
        dims[1].div_ceil(8),
        dims[2].div_ceil(4),
    ]
}

fn blur_dispatch(dims: [u32; 3]) -> [u32; 3] {
    [
        dims[0].div_ceil(BLOCK).div_ceil(8),
        dims[1].div_ceil(8),
        dims[2].div_ceil(4),
    ]
}

fn rows(matrix: [[f32; 3]; 3], offset: [f32; 3]) -> [[f32; 4]; 3] {
    [
        [matrix[0][0], matrix[0][1], matrix[0][2], offset[0]],
        [matrix[1][0], matrix[1][1], matrix[1][2], offset[1]],
        [matrix[2][0], matrix[2][1], matrix[2][2], offset[2]],
    ]
}

fn voxels_of(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}
