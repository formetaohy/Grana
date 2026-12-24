use std::collections::VecDeque;

use grana_base::exec::Cancel;
use grana_gpu::Readback;
use grana_gpu::layout::{storage, uniform};
use grana_store::Scratch;
use wgpu::{
    BindGroup, BindGroupLayout, Buffer, BufferUsages, CommandEncoder, ComputePipeline, Device,
    Queue, ShaderStages,
};

use super::schedule::{self, SubBox, Tap};
use crate::tile::{Box3, PARAMS_BYTES, Plan, TilePlan};
use crate::{JointGrid, JointSink, JointView, Spill};

struct TileCache {
    scratch: Option<Scratch>,
    offsets: Vec<Vec<Option<u64>>>,
    ready: Vec<Vec<bool>>,
}

impl TileCache {
    fn new(plan: &Plan, views: usize) -> Result<Self, String> {
        let mut offsets = Vec::with_capacity(plan.tiles.len());
        let mut ready = Vec::with_capacity(plan.tiles.len());
        let mut total = 0u64;
        for tile in &plan.tiles {
            let mut row = Vec::with_capacity(views);
            let mut flags = Vec::with_capacity(views);
            for planned in &tile.views {
                if let Some(q) = planned.q {
                    row.push(Some(total));
                    flags.push(false);
                    total += q.voxels();
                } else {
                    row.push(None);
                    flags.push(false);
                }
            }
            offsets.push(row);
            ready.push(flags);
        }
        let scratch = match total {
            0 => None,
            _ => Some(Scratch::acquire(total * 4).map_err(|error| error.to_string())?),
        };
        Ok(Self {
            scratch,
            offsets,
            ready,
        })
    }

    fn load(
        &mut self,
        tile: usize,
        view: usize,
        q: Box3,
        views: &[JointView<'_>],
    ) -> Result<Vec<f32>, String> {
        let offset = self.offsets[tile][view]
            .ok_or_else(|| "an active view has no cached source region".to_string())?;
        let count = q.voxels() as usize;
        let bytes = count * 4;
        let start = usize::try_from(offset * 4)
            .map_err(|_| "the tile cache offset lies outside the addressable range".to_string())?;
        if self.ready[tile][view] {
            let mapped = self
                .scratch
                .as_ref()
                .and_then(Scratch::bytes)
                .ok_or_else(|| "the tile cache is not mapped".to_string())?;
            let values = bytemuck::try_cast_slice::<u8, f32>(&mapped[start..start + bytes])
                .map_err(|error| format!("the tile cache is not aligned: {error}"))?;
            return Ok(values.to_vec());
        }
        let values = views[view].read_region(q.origin, q.dims)?;
        if values.len() != count {
            return Err(format!(
                "a multi-view source returned {} voxels for {count} requested",
                values.len()
            ));
        }
        let mapped = self
            .scratch
            .as_mut()
            .expect("a cached region has a tile cache")
            .bytes_mut()
            .map_err(|error| error.to_string())?;
        mapped[start..start + bytes].copy_from_slice(bytemuck::cast_slice(&values));
        self.ready[tile][view] = true;
        Ok(values)
    }
}

pub(crate) struct WorkspaceRun {
    pub(crate) start: u32,
    pub(crate) iterations: u32,
    pub(crate) tikhonov: f32,
    pub(crate) limits: schedule::Limits,
}

const CANCELLED: &str = "the multi-view deconvolution was cancelled";
const WORKGROUP: [u32; 3] = [8, 8, 4];
const READBACK_SLOTS: usize = 2;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    view_dims: [u32; 4],
    shared_dims: [u32; 4],
    kernel_dims: [u32; 4],
    origin: [f32; 4],
    shared_step: [f32; 4],
    view_step: [f32; 4],
    forward: [[f32; 4]; 3],
    inverse: [[f32; 4]; 3],
    s_dims: [u32; 4],
    s_origin: [u32; 4],
    core_dims: [u32; 4],
    core_origin: [u32; 4],
    r_dims: [u32; 4],
    r_origin: [u32; 4],
    q_dims: [u32; 4],
    q_origin: [u32; 4],
    p_dims: [u32; 4],
    p_origin: [u32; 4],
    kernel_bank: [u32; 4],
    dispatch_origin: [u32; 4],
    dispatch_dims: [u32; 4],
    pad_dims: [u32; 4],
}

pub(crate) struct Pipelines {
    layout: BindGroupLayout,
    project: ComputePipeline,
    pad_project: ComputePipeline,
    blur_ratio: ComputePipeline,
    correct: ComputePipeline,
    accumulate: ComputePipeline,
    update: ComputePipeline,
}

impl Pipelines {
    pub(crate) fn new(device: &Device) -> Self {
        assert_eq!(
            size_of::<Params>() as u64,
            PARAMS_BYTES,
            "the streaming joint parameters keep their uniform size"
        );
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
                storage(9, ShaderStages::COMPUTE, true),
                storage(10, ShaderStages::COMPUTE, true),
                storage(11, ShaderStages::COMPUTE, true),
                storage(12, ShaderStages::COMPUTE, false),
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
            project: pipeline("grana.restore.joint.project", "project"),
            pad_project: pipeline("grana.restore.joint.pad_project", "pad_project"),
            blur_ratio: pipeline("grana.restore.joint.blur_ratio", "blur_ratio"),
            correct: pipeline("grana.restore.joint.correct", "correct"),
            accumulate: pipeline("grana.restore.joint.accumulate", "accumulate"),
            update: pipeline("grana.restore.joint.update", "update"),
        }
    }
}

struct ViewWorkspace {
    group: BindGroup,
    params: Buffer,
    measured: Buffer,
    blur_taps: Buffer,
    corr_taps: Buffer,
    blur_strides: Option<[u32; 2]>,
    corr_strides: Option<[u32; 2]>,
}

struct Geometry {
    dims: [u32; 3],
    spacing: [f32; 3],
    kernel_dims: [u32; 3],
    kernel_layers: u32,
    kernel_band: u32,
    kernel_voxels: u32,
    flat_count: u32,
    forward: [[f32; 3]; 3],
    forward_offset: [f32; 3],
    inverse: [[f32; 3]; 3],
    inverse_offset: [f32; 3],
}

pub(crate) struct JointWorkspace<'a> {
    device: &'a Device,
    queue: &'a Queue,
    cancel: &'a Cancel,
    pipelines: &'a Pipelines,
    views: Vec<ViewWorkspace>,
    geometry: Vec<Geometry>,
    estimate: Buffer,
    numerator: Buffer,
    denominator: Buffer,
    readback: Readback,
    plan: Plan,
    shared_dims: [u32; 3],
    shared_spacing: [f32; 3],
    origin: [f32; 3],
    tikhonov: f32,
    limits: schedule::Limits,
    pacer: schedule::Pacer,
}

fn storage_limits(device: &Device) -> u64 {
    let limits = device.limits();
    limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size)
}

fn create_storage(device: &Device, cap: u64, label: &str, bytes: u64) -> Result<Buffer, String> {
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
}

impl<'a> JointWorkspace<'a> {
    pub(crate) fn new(
        device: &'a Device,
        queue: &'a Queue,
        cancel: &'a Cancel,
        pipelines: &'a Pipelines,
        shared: &JointGrid,
        views: &[JointView<'_>],
        plan: &Plan,
    ) -> Result<Self, String> {
        match grana_gpu::scoped(device, || {
            Self::allocate(device, queue, cancel, pipelines, shared, views, plan)
        }) {
            Ok(outcome) => outcome,
            Err(wgpu::Error::OutOfMemory { .. }) => Err(
                "the multi-view deconvolution ran out of graphics memory while allocating its workspace"
                    .to_string(),
            ),
            Err(error) => Err(format!(
                "the multi-view deconvolution workspace was rejected: {error}"
            )),
        }
    }

    fn allocate(
        device: &'a Device,
        queue: &'a Queue,
        cancel: &'a Cancel,
        pipelines: &'a Pipelines,
        shared: &JointGrid,
        views: &[JointView<'_>],
        plan: &Plan,
    ) -> Result<Self, String> {
        let cap = storage_limits(device);
        let bytes = |dims: [u32; 3]| voxels(dims) * 4;
        let estimate = create_storage(
            device,
            cap,
            "grana.restore.joint.estimate",
            bytes(plan.estimate_dims),
        )?;
        let numerator = create_storage(
            device,
            cap,
            "grana.restore.joint.numerator",
            bytes(plan.core_dims),
        )?;
        let denominator = create_storage(
            device,
            cap,
            "grana.restore.joint.denominator",
            bytes(plan.core_dims),
        )?;
        let proj_pad = create_storage(
            device,
            cap,
            "grana.restore.joint.proj_pad",
            bytes(plan.pad_dims),
        )?;
        let core_bytes = bytes(plan.core_dims);
        if core_bytes > device.limits().max_buffer_size {
            return Err(format!(
                "the multi-view deconvolution readback slots need {core_bytes} bytes, beyond the device limit of {} bytes",
                device.limits().max_buffer_size
            ));
        }
        let readback = Readback::new(
            device,
            "grana.restore.joint.readback",
            core_bytes,
            READBACK_SLOTS,
        );
        let mut workspaces = Vec::with_capacity(views.len());
        let mut geometry = Vec::with_capacity(views.len());
        for (index, view) in views.iter().enumerate() {
            let dimensions = |dims: [u32; 3]| {
                if dims == [0; 3] { [1, 1, 1] } else { dims }
            };
            let p_dims = dimensions(plan.view_p[index]);
            let q_dims = dimensions(plan.view_q[index]);
            let r_dims = dimensions(plan.view_r[index]);
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("grana.restore.joint.params"),
                size: PARAMS_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let taps = create_storage(
                device,
                cap,
                "grana.restore.joint.taps",
                (view.kernel.len() as u64 * 4).max(16),
            )?;
            queue.write_buffer(&taps, 0, bytemuck::cast_slice(view.kernel));
            let measured =
                create_storage(device, cap, "grana.restore.joint.measured", bytes(q_dims))?;
            let projected =
                create_storage(device, cap, "grana.restore.joint.projected", bytes(r_dims))?;
            let ratio_values =
                create_storage(device, cap, "grana.restore.joint.ratio", bytes(q_dims))?;
            let corrected =
                create_storage(device, cap, "grana.restore.joint.corrected", bytes(p_dims))?;
            let normalization = create_storage(
                device,
                cap,
                "grana.restore.joint.normalization",
                bytes(p_dims),
            )?;
            let tap_bytes = (u64::from(view.kernel_voxels) * size_of::<Tap>() as u64).max(16);
            let blur_taps =
                create_storage(device, cap, "grana.restore.joint.blur_taps", tap_bytes)?;
            let corr_taps =
                create_storage(device, cap, "grana.restore.joint.corr_taps", tap_bytes)?;
            let bindings = [
                params.as_entire_binding(),
                estimate.as_entire_binding(),
                measured.as_entire_binding(),
                projected.as_entire_binding(),
                ratio_values.as_entire_binding(),
                corrected.as_entire_binding(),
                normalization.as_entire_binding(),
                numerator.as_entire_binding(),
                denominator.as_entire_binding(),
                taps.as_entire_binding(),
                blur_taps.as_entire_binding(),
                corr_taps.as_entire_binding(),
                proj_pad.as_entire_binding(),
            ];
            let entries = bindings
                .into_iter()
                .enumerate()
                .map(|(slot, resource)| wgpu::BindGroupEntry {
                    binding: slot as u32,
                    resource,
                })
                .collect::<Vec<_>>();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("grana.restore.joint.group"),
                layout: &pipelines.layout,
                entries: &entries,
            });
            let flat_count = if view.kernel_layers <= 1 {
                let kv = view.kernel_voxels as usize;
                view.kernel[..kv]
                    .iter()
                    .filter(|&&weight| weight != 0.0)
                    .count() as u32
            } else {
                0
            };
            workspaces.push(ViewWorkspace {
                group,
                params,
                measured,
                blur_taps,
                corr_taps,
                blur_strides: None,
                corr_strides: None,
            });
            geometry.push(Geometry {
                dims: view.dims,
                spacing: view.spacing,
                kernel_dims: view.kernel_dims,
                kernel_layers: view.kernel_layers,
                kernel_band: view.kernel_band,
                kernel_voxels: view.kernel_voxels,
                flat_count,
                forward: view.forward,
                forward_offset: view.forward_offset,
                inverse: view.inverse,
                inverse_offset: view.inverse_offset,
            });
        }
        Ok(Self {
            device,
            queue,
            cancel,
            pipelines,
            views: workspaces,
            geometry,
            estimate,
            numerator,
            denominator,
            readback,
            plan: plan.clone(),
            shared_dims: shared.dims,
            shared_spacing: shared.spacing,
            origin: shared.origin,
            tikhonov: 0.0,
            limits: schedule::Limits::DEFAULT,
            pacer: schedule::Pacer::new(),
        })
    }

    pub(crate) fn run(
        mut self,
        views: &[JointView<'_>],
        initial: Spill,
        run: WorkspaceRun,
        cancel: &Cancel,
        sink: &mut JointSink<'_>,
    ) -> Result<Spill, String> {
        self.tikhonov = run.tikhonov;
        self.limits = run.limits;
        let mut front = initial;
        let mut back = Spill::create(self.shared_dims)?;
        let tiles = self.plan.tiles.clone();
        let mut cache = TileCache::new(&self.plan, views.len())?;
        let mut pending = VecDeque::with_capacity(READBACK_SLOTS);
        for iteration in run.start..run.iterations {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            for (tile_index, tile) in tiles.iter().enumerate() {
                if cancel.cancelled() {
                    return Err(CANCELLED.to_string());
                }
                if pending.len() == READBACK_SLOTS {
                    let finished = pending
                        .pop_front()
                        .expect("the readback ring holds a submitted tile");
                    self.collect(finished, &mut back)?;
                }
                let slot = self
                    .readback
                    .reserve()
                    .expect("a finished readback frees a staging slot");
                let submitted =
                    self.submit_tile(views, tile_index, tile, &front, &mut cache, slot)?;
                self.readback.submitted(submitted);
                self.readback.register();
                pending.push_back(tile.core);
            }
            while let Some(finished) = pending.pop_front() {
                self.collect(finished, &mut back)?;
            }
            self.pacer.finish(self.device)?;
            std::mem::swap(&mut front, &mut back);
            (sink.progress)(iteration + 1, run.iterations);
            (sink.state)(iteration + 1, &front)?;
        }
        front.validate()?;
        Ok(front)
    }

    fn collect(&mut self, core: Box3, back: &mut Spill) -> Result<(), String> {
        let bytes = core.voxels() as usize * 4;
        self.readback
            .take_with(self.device, grana_gpu::Poll::Await, |_slot, range| {
                let values = bytemuck::try_cast_slice::<u8, f32>(&range[..bytes])
                    .map_err(|error| format!("the readback buffer is not aligned: {error}"))?;
                back.write_region(core.origin, core.dims, values)
            })?
            .ok_or_else(|| "the multi-view mapping reported no result".to_string())?
    }

    fn params_for(&self, view: usize, tile: &TilePlan) -> Params {
        let geometry = &self.geometry[view];
        let planned = tile.views[view];
        let dims = |boxed: Option<Box3>| {
            boxed.map_or([1, 0, 0, 0], |held| {
                [held.dims[0], held.dims[1], held.dims[2], 0]
            })
        };
        let origin = |boxed: Option<Box3>| {
            boxed.map_or([0; 4], |held| {
                [held.origin[0], held.origin[1], held.origin[2], 0]
            })
        };
        Params {
            view_dims: [geometry.dims[0], geometry.dims[1], geometry.dims[2], 0],
            shared_dims: [
                self.shared_dims[0],
                self.shared_dims[1],
                self.shared_dims[2],
                0,
            ],
            kernel_dims: [
                geometry.kernel_dims[0],
                geometry.kernel_dims[1],
                geometry.kernel_dims[2],
                0,
            ],
            origin: [
                self.origin[0],
                self.origin[1],
                self.origin[2],
                self.tikhonov,
            ],
            shared_step: [
                self.shared_spacing[0],
                self.shared_spacing[1],
                self.shared_spacing[2],
                0.0,
            ],
            view_step: [
                geometry.spacing[0],
                geometry.spacing[1],
                geometry.spacing[2],
                0.0,
            ],
            forward: rows(geometry.forward, geometry.forward_offset),
            inverse: rows(geometry.inverse, geometry.inverse_offset),
            s_dims: [
                tile.estimate.dims[0],
                tile.estimate.dims[1],
                tile.estimate.dims[2],
                0,
            ],
            s_origin: [
                tile.estimate.origin[0],
                tile.estimate.origin[1],
                tile.estimate.origin[2],
                0,
            ],
            core_dims: [tile.core.dims[0], tile.core.dims[1], tile.core.dims[2], 0],
            core_origin: [
                tile.core.origin[0],
                tile.core.origin[1],
                tile.core.origin[2],
                0,
            ],
            r_dims: dims(planned.r),
            r_origin: origin(planned.r),
            q_dims: dims(planned.q),
            q_origin: origin(planned.q),
            p_dims: dims(planned.p),
            p_origin: origin(planned.p),
            kernel_bank: [
                geometry.kernel_layers,
                geometry.kernel_band,
                geometry.kernel_voxels,
                geometry.flat_count,
            ],
            dispatch_origin: [0; 4],
            dispatch_dims: [0; 4],
            pad_dims: [0; 4],
        }
    }

    fn submit_box(
        &mut self,
        pipeline: &ComputePipeline,
        params_buf: &Buffer,
        group: &BindGroup,
        base: &Params,
        sub: SubBox,
    ) -> Result<(), String> {
        if self.cancel.cancelled() {
            return Err(CANCELLED.to_string());
        }
        let mut params = *base;
        params.dispatch_origin = [sub.origin[0], sub.origin[1], sub.origin[2], 0];
        params.dispatch_dims = [sub.dims[0], sub.dims[1], sub.dims[2], 0];
        self.queue
            .write_buffer(params_buf, 0, bytemuck::bytes_of(&params));
        let mut encoder = new_encoder(self.device);
        dispatch(&mut encoder, pipeline, group, sub.dims);
        let submitted = self.queue.submit([encoder.finish()]);
        self.pacer.track(
            self.device,
            submitted,
            sub.work,
            self.limits.in_flight_work,
            self.cancel,
        )
    }

    fn submit_tile(
        &mut self,
        views: &[JointView<'_>],
        tile_index: usize,
        tile: &TilePlan,
        front: &Spill,
        cache: &mut TileCache,
        slot: usize,
    ) -> Result<wgpu::SubmissionIndex, String> {
        let device = self.device;
        let queue = self.queue;
        let pipelines = self.pipelines;
        let packed = front.read_region(tile.estimate.origin, tile.estimate.dims)?;
        queue.write_buffer(&self.estimate, 0, bytemuck::cast_slice(&packed));
        let mut setup = new_encoder(device);
        setup.clear_buffer(&self.numerator, 0, None);
        setup.clear_buffer(&self.denominator, 0, None);
        let setup_sub = queue.submit([setup.finish()]);
        self.pacer.track(
            device,
            setup_sub,
            tile.core.voxels() * 4,
            self.limits.in_flight_work,
            self.cancel,
        )?;

        for index in 0..self.views.len() {
            if self.cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let Some(planned) = tile.views[index].p else {
                continue;
            };
            let r = tile.views[index]
                .r
                .expect("an active view plans its projected box");
            let q = tile.views[index]
                .q
                .expect("an active view plans its ratio box");
            let pixels = cache.load(tile_index, index, q, views)?;
            let params = self.params_for(index, tile);
            let geometry = &self.geometry[index];
            let kv = geometry.kernel_voxels;
            let layers = geometry.kernel_layers;
            let flat_count = geometry.flat_count;
            let lim = geometry.dims;
            let c = [
                geometry.kernel_dims[0] / 2,
                geometry.kernel_dims[1] / 2,
                geometry.kernel_dims[2] / 2,
            ];
            let s_dims = [
                q.dims[0] + c[0] * 2,
                q.dims[1] + c[1] * 2,
                q.dims[2] + c[2] * 2,
            ];
            let mut params = params;
            params.pad_dims = [s_dims[0], s_dims[1], s_dims[2], 0];
            let (group, params_buf) = {
                let workspace = &mut self.views[index];
                queue.write_buffer(&workspace.params, 0, bytemuck::bytes_of(&params));
                queue.write_buffer(&workspace.measured, 0, bytemuck::cast_slice(&pixels));
                if layers <= 1 {
                    if workspace.blur_strides != Some([s_dims[0], s_dims[1]]) {
                        let flat = schedule::flat_taps(
                            views[index].kernel,
                            views[index].kernel_dims,
                            s_dims[0],
                            s_dims[1],
                        );
                        queue.write_buffer(&workspace.blur_taps, 0, bytemuck::cast_slice(&flat));
                        workspace.blur_strides = Some([s_dims[0], s_dims[1]]);
                    }
                    if workspace.corr_strides != Some([q.dims[0], q.dims[1]]) {
                        let flat = schedule::flat_taps(
                            views[index].kernel,
                            views[index].kernel_dims,
                            q.dims[0],
                            q.dims[1],
                        );
                        queue.write_buffer(&workspace.corr_taps, 0, bytemuck::cast_slice(&flat));
                        workspace.corr_strides = Some([q.dims[0], q.dims[1]]);
                    }
                }
                (workspace.group.clone(), workspace.params.clone())
            };

            for sub in schedule::sub_boxes(r.dims, self.limits, |_, _| 16) {
                self.submit_box(&pipelines.project, &params_buf, &group, &params, sub)?;
            }
            if layers <= 1 {
                for sub in schedule::sub_boxes(s_dims, self.limits, |_, _| 24) {
                    self.submit_box(&pipelines.pad_project, &params_buf, &group, &params, sub)?;
                }
            }
            let blur_boxes = if layers <= 1 {
                schedule::sub_boxes(q.dims, self.limits, |_, _| u64::from(flat_count.max(1)))
            } else {
                schedule::sub_boxes(q.dims, self.limits, |_, _| u64::from(kv) * 4)
            };
            for sub in blur_boxes {
                self.submit_box(&pipelines.blur_ratio, &params_buf, &group, &params, sub)?;
            }
            for sub in schedule::sub_boxes(planned.dims, self.limits, |origin, sub_dims| {
                let inside = (0..3).all(|axis| {
                    let lo = planned.origin[axis] + origin[axis];
                    let hi = lo + sub_dims[axis] - 1;
                    lo >= c[axis]
                        && lo.saturating_sub(c[axis]) >= q.origin[axis]
                        && hi + c[axis] < q.origin[axis] + q.dims[axis]
                        && hi + c[axis] < lim[axis]
                });
                if layers <= 1 && inside {
                    u64::from(flat_count.max(1))
                } else {
                    u64::from(kv) * 8
                }
            }) {
                self.submit_box(&pipelines.correct, &params_buf, &group, &params, sub)?;
            }
            for sub in schedule::sub_boxes(tile.core.dims, self.limits, |_, _| 64) {
                self.submit_box(&pipelines.accumulate, &params_buf, &group, &params, sub)?;
            }
        }
        let update_params = self.params_for(0, tile);
        let (group, params_buf) = (self.views[0].group.clone(), self.views[0].params.clone());
        for sub in schedule::sub_boxes(tile.core.dims, self.limits, |_, _| 16) {
            self.submit_box(&pipelines.update, &params_buf, &group, &update_params, sub)?;
        }
        let bytes = tile.core.voxels() * 4;
        let mut encoder = new_encoder(device);
        self.readback
            .stage(&mut encoder, slot, 0, &self.numerator, bytes);
        let submitted = queue.submit([encoder.finish()]);
        self.pacer.track(
            device,
            submitted.clone(),
            tile.core.voxels() * 4,
            self.limits.in_flight_work,
            self.cancel,
        )?;
        Ok(submitted)
    }
}

fn new_encoder(device: &Device) -> CommandEncoder {
    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("grana.restore.joint"),
    })
}

fn dispatch(
    encoder: &mut CommandEncoder,
    pipeline: &ComputePipeline,
    group: &BindGroup,
    dims: [u32; 3],
) {
    let groups = [
        dims[0].div_ceil(WORKGROUP[0]),
        dims[1].div_ceil(WORKGROUP[1]),
        dims[2].div_ceil(WORKGROUP[2]),
    ];
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("grana.restore.joint.pass"),
        timestamp_writes: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
}

fn rows(matrix: [[f32; 3]; 3], offset: [f32; 3]) -> [[f32; 4]; 3] {
    [
        [matrix[0][0], matrix[0][1], matrix[0][2], offset[0]],
        [matrix[1][0], matrix[1][1], matrix[1][2], offset[1]],
        [matrix[2][0], matrix[2][1], matrix[2][2], offset[2]],
    ]
}

fn voxels(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}
