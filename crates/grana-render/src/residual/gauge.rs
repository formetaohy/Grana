use grana_gpu::layout::{storage, texture, uniform};
use grana_gpu::{Pipelines, Poll, Readback};
use wgpu::{
    BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingResource, BindingType, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, ComputePassDescriptor, ComputePipeline, Device, PipelineLayoutDescriptor,
    ShaderModuleDescriptor, ShaderSource, ShaderStages, StorageTextureAccess, TextureFormat,
    TextureViewDimension,
};

use super::QUANTUM;
use crate::temporal::History;

const SHADER: &str = concat!(
    include_str!("../shader/color.wgsl"),
    "\n",
    include_str!("../shader/residual.wgsl")
);

const WORKGROUP: u32 = 8;

const WORDS: u64 = 8;

const SLOTS: usize = 1;

#[derive(Clone, Copy)]
pub(super) struct Measure {
    pub(super) region: [u32; 4],
    pub(super) exposure: f32,
    pub(super) generation: u64,
    pub(super) index: u32,
    pub(super) judged: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Tally {
    live: u32,
    worst: u32,
}

impl Tally {
    fn of(bytes: &[u8]) -> Self {
        let words = bytes.as_chunks::<4>().0;
        assert_eq!(
            words.len(),
            2,
            "a residual tally holds a live count and a worst residual"
        );
        Self {
            live: u32::from_ne_bytes(words[0]),
            worst: u32::from_ne_bytes(words[1]),
        }
    }

    pub(super) fn live(self) -> u32 {
        self.live
    }

    pub(super) fn residual(self) -> f32 {
        self.worst as f32 / QUANTUM
    }
}

#[derive(Clone, Copy)]
pub(super) struct Reading {
    pub(super) generation: u64,
    pub(super) index: u32,
    pub(super) tally: Tally,
}

pub(super) struct Gauge {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    limit: Buffer,
    tally: Buffer,
    readback: Readback,
    staged: Option<Staged>,
    codes: f32,
}

#[derive(Clone, Copy)]
struct Staged {
    generation: u64,
    index: u32,
}

impl Gauge {
    pub(super) fn new(device: &Device, codes: f32, pipelines: &Pipelines) -> Self {
        assert!(codes > 0.0, "a presentation names its code value count");
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.residual.layout"),
            entries: &[
                uniform(0, ShaderStages::COMPUTE),
                texture(1, ShaderStages::COMPUTE),
                texture(2, ShaderStages::COMPUTE),
                texture(3, ShaderStages::COMPUTE),
                BindGroupLayoutEntry {
                    binding: 4,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::StorageTexture {
                        access: StorageTextureAccess::WriteOnly,
                        format: TextureFormat::R32Uint,
                        view_dimension: TextureViewDimension::D2,
                    },
                    count: None,
                },
                storage(5, ShaderStages::COMPUTE, false),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.residual.pipeline.layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.residual"),
            source: ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("grana.residual"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("gauge"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        let limit = device.create_buffer(&BufferDescriptor {
            label: Some("grana.residual.limit"),
            size: size_of::<Limit>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tally = device.create_buffer(&BufferDescriptor {
            label: Some("grana.residual.tally"),
            size: WORDS,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let readback = Readback::new(device, "grana.residual.readback", WORDS, SLOTS);
        Self {
            pipeline,
            layout,
            limit,
            tally,
            readback,
            staged: None,
            codes,
        }
    }

    pub(super) fn stage(
        &mut self,
        device: &Device,
        upload: &mut crate::upload::Upload,
        encoder: &mut CommandEncoder,
        history: &History,
        measure: Measure,
    ) {
        assert!(
            measure.region[2] > 0 && measure.region[3] > 0,
            "a residual reduction covers a positive surface"
        );
        let slot = match measure.judged {
            true => Some(
                self.readback
                    .reserve()
                    .expect("a judged sample reserves the readback slot the one before released"),
            ),
            false => None,
        };
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.residual.group"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: self.limit.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(history.resolved()),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::TextureView(history.read_statistics()),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(history.read_spread()),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(history.mask()),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: self.tally.as_entire_binding(),
                },
            ],
        });
        upload.buffer(
            &self.limit,
            0,
            bytemuck::bytes_of(&Limit::new(measure, self.codes)),
        );
        upload.buffer(&self.tally, 0, bytemuck::cast_slice(&[0u32; 2]));
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                label: Some("grana.residual.pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(
                measure.region[2].div_ceil(WORKGROUP),
                measure.region[3].div_ceil(WORKGROUP),
                1,
            );
        }
        if let Some(slot) = slot {
            self.readback.stage(encoder, slot, 0, &self.tally, WORDS);
            self.staged = Some(Staged {
                generation: measure.generation,
                index: measure.index,
            });
        }
    }

    pub(super) fn poll(&mut self, device: &Device, poll: Poll) -> Result<Option<Reading>, String> {
        let measured = self
            .readback
            .take_with(device, poll, |_, bytes| Tally::of(bytes))?;
        let Some(tally) = measured else {
            return Ok(None);
        };
        let staged = self
            .staged
            .take()
            .expect("every residual readback is staged with its generation");
        Ok(Some(Reading {
            generation: staged.generation,
            index: staged.index,
            tally,
        }))
    }

    pub(super) fn submitted(&mut self, index: wgpu::SubmissionIndex) {
        self.readback.submitted(index);
    }

    pub(super) fn outstanding(&self) -> Option<u32> {
        self.staged.map(|staged| staged.index)
    }

    pub(super) fn register(&mut self) {
        self.readback.register();
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Limit {
    region: [u32; 4],
    scale: [f32; 4],
}

impl Limit {
    fn new(measure: Measure, codes: f32) -> Self {
        Self {
            region: measure.region,
            scale: [codes, measure.exposure, super::TARGET, 0.0],
        }
    }
}
