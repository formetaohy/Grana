use grana_gpu::layout::{storage, texel, uniform};
use grana_gpu::{Pipelines, Poll, Readback};
use wgpu::{
    BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindingResource, Buffer, BufferDescriptor, BufferUsages, CommandEncoder, ComputePassDescriptor,
    ComputePipeline, Device, PipelineLayoutDescriptor, ShaderStages, util::DeviceExt,
};

use super::QUANTUM;
use crate::shader::Part;
use crate::temporal::History;

const PARTS: &[Part] = &[
    Part::Fragment(crate::shader::COLOR),
    Part::Fragment(crate::shader::SETTLE_CONSTANTS),
    Part::Fragment(crate::shader::SETTLE),
    Part::Fragment(crate::shader::RESIDUAL),
];

const WORKGROUP: u32 = 8;

const WORDS: u64 = 16;

const SLOTS: usize = 1;

#[derive(Clone, Copy)]
pub(super) struct Measure {
    pub(super) region: [u32; 4],
    pub(super) exposure: f32,
    pub(super) transparent: bool,
    pub(super) generation: u64,
    pub(super) stamp: u64,
    pub(super) index: u32,
}

#[derive(Clone, Copy)]
pub(super) struct Tally {
    live: u32,
    worst: u32,
    frozen: u32,
}

impl Tally {
    fn of(bytes: &[u8]) -> Self {
        let words = bytes.as_chunks::<4>().0;
        assert_eq!(
            words.len(),
            4,
            "a residual tally holds a live count, a worst residual and a frozen count"
        );
        Self {
            live: u32::from_ne_bytes(words[0]),
            worst: u32::from_ne_bytes(words[1]),
            frozen: u32::from_ne_bytes(words[2]),
        }
    }

    pub(super) fn live(self) -> u32 {
        self.live
    }

    pub(super) fn frozen(self) -> u32 {
        self.frozen
    }

    pub(super) fn residual(self) -> f32 {
        self.worst as f32 / QUANTUM
    }
}

#[derive(Clone, Copy)]
pub(super) struct Reading {
    pub(super) generation: u64,
    pub(super) stamp: u64,
    pub(super) index: u32,
    pub(super) pixels: u64,
    pub(super) tally: Tally,
}

pub(super) struct Gauge {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    limit: Buffer,
    tally: Buffer,
    clear: Buffer,
    readback: Readback,
    staged: Option<Staged>,
    codes: f32,
}

#[derive(Clone, Copy)]
struct Staged {
    generation: u64,
    stamp: u64,
    index: u32,
    pixels: u64,
}

impl Gauge {
    pub(super) fn new(device: &Device, codes: f32, pipelines: &Pipelines) -> Self {
        assert!(codes > 0.0, "a presentation names its code value count");
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("grana.residual.layout"),
            entries: &[
                uniform(0, ShaderStages::COMPUTE),
                texel(1, ShaderStages::COMPUTE),
                storage(2, ShaderStages::COMPUTE, true),
                texel(3, ShaderStages::COMPUTE),
                storage(4, ShaderStages::COMPUTE, false),
                storage(5, ShaderStages::COMPUTE, true),
                storage(6, ShaderStages::COMPUTE, true),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("grana.residual.pipeline.layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = crate::shader::module(device, "grana.residual", PARTS);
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
        let clear = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grana.residual.clear"),
            contents: bytemuck::cast_slice(&[0u32; 8]),
            usage: BufferUsages::COPY_SRC,
        });
        let readback = Readback::new(device, "grana.residual.readback", WORDS, SLOTS);
        Self {
            pipeline,
            layout,
            limit,
            tally,
            clear,
            readback,
            staged: None,
            codes,
        }
    }

    pub(super) fn stage(
        &mut self,
        device: &Device,
        upload: &mut grana_gpu::Upload,
        encoder: &mut CommandEncoder,
        history: &History,
        measure: Measure,
    ) {
        assert!(
            measure.region[2] > 0 && measure.region[3] > 0,
            "a residual reduction covers a positive surface"
        );
        let slot = self
            .readback
            .reserve()
            .expect("a measured sample reserves the readback slot the one before released");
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
                    resource: BindingResource::TextureView(history.read_first()),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: history.states().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::TextureView(history.read_second()),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: self.tally.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: history.counts().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: history.squares().as_entire_binding(),
                },
            ],
        });
        upload.buffer(
            &self.limit,
            0,
            bytemuck::bytes_of(&Limit::new(measure, self.codes)),
        );
        encoder.copy_buffer_to_buffer(&self.clear, 0, &self.tally, 0, WORDS);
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
        self.readback.stage(encoder, slot, 0, &self.tally, WORDS);
        self.staged = Some(Staged {
            generation: measure.generation,
            stamp: measure.stamp,
            index: measure.index,
            pixels: u64::from(measure.region[2]) * u64::from(measure.region[3]),
        });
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
            .expect("every residual readback is staged with its frame stamp");
        Ok(Some(Reading {
            generation: staged.generation,
            stamp: staged.stamp,
            index: staged.index,
            pixels: staged.pixels,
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
    flags: [f32; 4],
}

impl Limit {
    fn new(measure: Measure, codes: f32) -> Self {
        Self {
            region: measure.region,
            scale: [
                codes,
                measure.exposure,
                super::target(),
                crate::residual::hits(),
            ],
            flags: [f32::from(u8::from(measure.transparent)), 0.0, 0.0, 0.0],
        }
    }
}
