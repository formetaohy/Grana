mod joint;
mod pipeline;
mod workspace;

use std::collections::HashMap;

use grana_optics::KernelBank;

use self::pipeline::Pipelines;
use self::workspace::Workspace;

use crate::{BLOCK, Job, JointGrid, JointOutcome, JointSink, JointView, Spill};

const WORKGROUP: [u32; 3] = [8, 8, 4];
const BATCH_VOXELS: u64 = 16 << 20;
const BATCH_BYTES: u64 = 512 << 20;
const POOL_LIMIT: u64 = 64 << 20;
const JOINT_ATTEMPTS: u32 = 3;
const JOINT_FLOOR: u64 = 16 << 20;
const ITERATION_CHUNK: u32 = 8;
const CANCELLED: &str = "the deconvolution was cancelled";

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Dims {
    volume: [u32; 4],
    kernel: [u32; 4],
    padded: [u32; 4],
}

struct Pooled {
    workspace: Workspace,
    bytes: u64,
}

struct Active {
    workspace: Workspace,
    remaining: u32,
    current: usize,
    bytes: u64,
}

fn check_device() -> Result<(), String> {
    match grana_gpu::health() {
        Some(report) => Err(report.detail),
        None => Ok(()),
    }
}

pub(crate) struct JointRun {
    pub(crate) iterations: u32,
    pub(crate) tikhonov: f32,
    pub(crate) tile: Option<u32>,
    pub(crate) start: u32,
    pub(crate) budget: u64,
    pub(crate) memory: Option<u64>,
}

pub(crate) struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines: Pipelines,
    joint: joint::Pipelines,
    workspaces: HashMap<[u32; 3], Vec<Pooled>>,
    pooled: u64,
    init_bytes: u64,
}

impl Gpu {
    pub(crate) fn new() -> Result<Self, String> {
        let headless = grana_gpu::Headless::shared()?;
        let pipelines = match grana_gpu::scoped(&headless.device, || {
            let pipelines = Pipelines::new(&headless.device);
            let joint = joint::Pipelines::new(&headless.device);
            (pipelines, joint)
        }) {
            Ok(pipelines) => pipelines,
            Err(wgpu::Error::OutOfMemory { .. }) => {
                return Err("the deconvolution pipelines ran out of graphics memory".to_string());
            }
            Err(error) => {
                return Err(format!(
                    "the deconvolution pipelines were rejected by the device: {error}"
                ));
            }
        };
        let init_bytes = grana_gpu::allocated_bytes(&headless.device).unwrap_or(0);
        Ok(Self {
            device: headless.device,
            queue: headless.queue,
            pipelines: pipelines.0,
            joint: pipelines.1,
            workspaces: HashMap::new(),
            pooled: 0,
            init_bytes,
        })
    }

    pub(crate) fn allocated_bytes(&self) -> u64 {
        grana_gpu::allocated_bytes(&self.device).unwrap_or(self.init_bytes)
    }

    fn reported_bytes(&self) -> Option<u64> {
        grana_gpu::allocated_bytes(&self.device)
    }

    pub(crate) fn restore_batch(
        &mut self,
        bank: &KernelBank,
        jobs: &[Job<'_>],
        cancel: &grana_base::exec::Cancel,
    ) -> Result<Vec<Vec<f32>>, String> {
        let kernel = bank.dims();
        let mut results = Vec::with_capacity(jobs.len());
        let mut start = 0;
        while start < jobs.len() {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            check_device()?;
            let mut end = start;
            let mut voxels = 0;
            let mut memory = 0;
            while end < jobs.len() {
                let job_voxels = voxels_of(jobs[end].dims);
                let job_memory = workspace_memory(jobs[end].dims, kernel, bank);
                if end > start
                    && (voxels + job_voxels > BATCH_VOXELS || memory + job_memory > BATCH_BYTES)
                {
                    break;
                }
                if end == start && job_memory > BATCH_BYTES {
                    return Err(format!(
                        "one deconvolution job needs {:.1} MiB of graphics memory, above the {:.1} MiB batch limit",
                        job_memory as f64 / (1u64 << 20) as f64,
                        BATCH_BYTES as f64 / (1u64 << 20) as f64,
                    ));
                }
                voxels += job_voxels;
                memory += job_memory;
                end += 1;
            }
            results.extend(self.run(bank, &jobs[start..end], cancel)?);
            start = end;
        }
        Ok(results)
    }

    fn run(
        &mut self,
        bank: &KernelBank,
        jobs: &[Job<'_>],
        cancel: &grana_base::exec::Cancel,
    ) -> Result<Vec<Vec<f32>>, String> {
        let kernel = bank.dims();
        let mut active = Vec::with_capacity(jobs.len());
        for job in jobs {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let bases = bases(job, bank);
            let (workspace, bytes) = self.take(job.dims, kernel, bank, &bases)?;
            let uniform = Dims {
                volume: [job.dims[0], job.dims[1], job.dims[2], 0],
                kernel: [kernel[0], kernel[1], kernel[2], 0],
                padded: [
                    workspace.padded[0],
                    workspace.padded[1],
                    workspace.padded[2],
                    workspace.stride,
                ],
            };
            workspace.write_uniforms(&self.queue, &uniform);
            workspace.write_source(&self.queue, job.source);
            active.push(Active {
                workspace,
                remaining: job.iterations,
                current: 0,
                bytes,
            });
        }
        let mut first = true;
        loop {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("grana.restore"),
                });
            if first {
                for active in &active {
                    encoder.copy_buffer_to_buffer(
                        &active.workspace.measured,
                        0,
                        &active.workspace.estimate[0],
                        0,
                        active.workspace.bytes(),
                    );
                }
                first = false;
            }
            for active in &mut active {
                let steps = active.remaining.min(ITERATION_CHUNK);
                let pad = pad_dispatch(active.workspace.padded);
                let convolution = convolution_dispatch(active.workspace.dims);
                for _ in 0..steps {
                    for (pipeline, groups) in [
                        (&self.pipelines.pad_estimate, pad),
                        (&self.pipelines.blur, convolution),
                        (&self.pipelines.pad_ratio, pad),
                        (&self.pipelines.correct, convolution),
                    ] {
                        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                            label: Some("grana.restore.pass"),
                            timestamp_writes: None,
                        });
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, active.workspace.group(active.current), &[]);
                        pass.dispatch_workgroups(groups[0], groups[1], groups[2]);
                    }
                    active.current = 1 - active.current;
                }
                active.remaining -= steps;
            }
            let finished = active.iter().all(|active| active.remaining == 0);
            if finished {
                for active in &active {
                    encoder.copy_buffer_to_buffer(
                        &active.workspace.estimate[active.current],
                        0,
                        &active.workspace.staging,
                        0,
                        active.workspace.bytes(),
                    );
                }
            }
            let submitted = self.queue.submit([encoder.finish()]);
            if !finished {
                grana_gpu::drain(&self.device, Some(submitted))?;
                check_device()?;
                continue;
            }
            let mut mapped = Vec::with_capacity(active.len());
            for active in &active {
                let slice = active.workspace.staging.slice(..active.workspace.bytes());
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                slice.map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
                mapped.push((slice, receiver));
            }
            grana_gpu::drain(&self.device, Some(submitted))?;
            check_device()?;
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let mut results = Vec::with_capacity(active.len());
            for (index, (slice, receiver)) in mapped.into_iter().enumerate() {
                match receiver.recv() {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        return Err(format!(
                            "the graphics device dropped the restore staging buffer: {error}"
                        ));
                    }
                    Err(_) => return Err("the restore mapping reported no result".to_string()),
                }
                let Ok(range) = slice.get_mapped_range() else {
                    return Err("the graphics device dropped the mapped restore buffer".to_string());
                };
                results.push(bytemuck::cast_slice::<u8, f32>(&range).to_vec());
                drop(range);
                active[index].workspace.staging.unmap();
            }
            for active in active {
                self.store(active.workspace, active.bytes);
            }
            return Ok(results);
        }
    }

    pub(crate) fn joint_restore(
        &mut self,
        shared: &JointGrid,
        initial: Spill,
        views: &[JointView<'_>],
        cancel: &grana_base::exec::Cancel,
        run: JointRun,
        sink: &mut JointSink<'_>,
    ) -> Result<JointOutcome, String> {
        let init = self.init_bytes;
        let mut budget = run.budget.max(1);
        let mut attempts = 0u32;
        let mut peak = init;
        loop {
            attempts += 1;
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            let host_allowance = run.memory;
            let available = budget.saturating_sub(init);
            if available == 0 {
                if let Some(planned) = sink.planned.as_deref_mut() {
                    planned(0, 0, init);
                }
                return Err(format!(
                    "the multi-view deconvolution graphics memory budget of {:.1} MiB is below the {:.1} MiB held by graphics initialization; raise --gpu-budget, lower --jobs or process a smaller timepoint/extent, then rerun with --resume",
                    budget as f64 / (1u64 << 20) as f64,
                    init as f64 / (1u64 << 20) as f64,
                ));
            }
            let plan = match run.tile {
                Some(edge) => crate::tile::plan(shared, views, edge),
                None => match crate::tile::choose(shared, views, available, host_allowance) {
                    Ok(plan) => plan,
                    Err(exceeded) => {
                        let required = init.saturating_add(exceeded.gpu_bytes);
                        if let Some(planned) = sink.planned.as_deref_mut() {
                            planned(0, exceeded.gpu_bytes, required);
                        }
                        return Err(format!(
                            "{} (including {:.1} MiB of graphics initialization)",
                            exceeded.detail,
                            init as f64 / (1u64 << 20) as f64,
                        ));
                    }
                },
            };
            let planned_total = init.saturating_add(plan.bytes());
            if plan.bytes() > available {
                if let Some(planned) = sink.planned.as_deref_mut() {
                    planned(plan.edge(), plan.bytes(), planned_total);
                }
                return Err(format!(
                    "the tiled multi-view deconvolution needs {:.1} MiB of graphics memory, above the {:.1} MiB the graphics allowance leaves free; raise --gpu-budget, lower --jobs or process a smaller timepoint/extent, then rerun with --resume",
                    plan.bytes() as f64 / (1u64 << 20) as f64,
                    available as f64 / (1u64 << 20) as f64,
                ));
            }
            peak = peak.max(planned_total);
            if let Some(planned) = sink.planned.as_deref_mut() {
                planned(plan.edge(), plan.bytes(), planned_total);
            }
            let restored = {
                let workspace = joint::JointWorkspace::new(
                    &self.device,
                    &self.queue,
                    &self.joint,
                    shared,
                    views,
                    &plan,
                );
                match workspace {
                    Ok(workspace) => {
                        let used = self.reported_bytes().unwrap_or(planned_total);
                        peak = peak.max(used);
                        if used > budget {
                            if let Some(planned) = sink.planned.as_deref_mut() {
                                planned(plan.edge(), plan.bytes(), used);
                            }
                            return Err(format!(
                                "the multi-view deconvolution workspace holds {:.1} MiB of graphics memory, above the {:.1} MiB budget; raise --gpu-budget, lower --jobs or process a smaller timepoint/extent, then rerun with --resume",
                                used as f64 / (1u64 << 20) as f64,
                                budget as f64 / (1u64 << 20) as f64,
                            ));
                        }
                        let mut front = Spill::create(shared.dims)?;
                        front.copy_from(&initial)?;
                        workspace.run(
                            views,
                            front,
                            joint::WorkspaceRun {
                                start: run.start,
                                iterations: run.iterations,
                                tikhonov: run.tikhonov,
                            },
                            cancel,
                            sink,
                        )
                    }
                    Err(detail) => Err(detail),
                }
            };
            let health = grana_gpu::health();
            match (restored, health) {
                (Ok(state), None) => {
                    return Ok(JointOutcome {
                        state,
                        peak_gpu_bytes: peak,
                        retries: attempts - 1,
                    });
                }
                (Ok(_), Some(report)) | (Err(_), Some(report)) => {
                    return Err(report.detail);
                }
                (Err(detail), None) => {
                    let next = (budget / 2).max(init.saturating_add(JOINT_FLOOR));
                    if attempts < JOINT_ATTEMPTS
                        && retryable(&detail)
                        && next < budget
                        && !cancel.cancelled()
                    {
                        if let Some(retry) = sink.retry.as_deref_mut() {
                            retry(attempts + 1, &detail);
                        }
                        self.clear_pool();
                        budget = next;
                        continue;
                    }
                    return Err(detail);
                }
            }
        }
    }

    pub(crate) fn clear_pool(&mut self) {
        self.workspaces.clear();
        self.pooled = 0;
    }

    fn take(
        &mut self,
        dims: [u32; 3],
        kernel: [u32; 3],
        bank: &KernelBank,
        bases: &[u32],
    ) -> Result<(Workspace, u64), String> {
        let taps_bytes = bank.values().len() as u64 * 4;
        if let Some(pool) = self.workspaces.get_mut(&dims) {
            while let Some(pooled) = pool.pop() {
                if pooled.workspace.kernel == kernel && pooled.workspace.fits_taps(taps_bytes) {
                    self.queue.write_buffer(
                        &pooled.workspace.taps,
                        0,
                        bytemuck::cast_slice(bank.values()),
                    );
                    self.queue.write_buffer(
                        &pooled.workspace.bases,
                        0,
                        bytemuck::cast_slice(bases),
                    );
                    self.pooled = self.pooled.saturating_sub(pooled.bytes);
                    return Ok((pooled.workspace, pooled.bytes));
                }
                self.pooled = self.pooled.saturating_sub(pooled.bytes);
            }
        }
        let memory = workspace_memory(dims, kernel, bank);
        let workspace = Workspace::new(
            &self.device,
            &self.queue,
            &self.pipelines,
            dims,
            kernel,
            bases,
            bank.values(),
        )?;
        Ok((workspace, memory))
    }

    fn store(&mut self, workspace: Workspace, bytes: u64) {
        if self.pooled + bytes > POOL_LIMIT {
            return;
        }
        self.pooled += bytes;
        self.workspaces
            .entry(workspace.dims)
            .or_default()
            .push(Pooled { workspace, bytes });
    }
}

fn bases(job: &Job<'_>, bank: &KernelBank) -> Vec<u32> {
    let kernel = bank.dims();
    let voxels = kernel[0] * kernel[1] * kernel[2];
    let depth = job.dims[2] + kernel[2] - 1;
    (0..depth)
        .map(|padded| {
            let source = mirror(padded as i32 - (kernel[2] / 2) as i32, job.dims[2]);
            bank.layer(job.first_plane, source) * voxels
        })
        .collect()
}

fn workspace_memory(dims: [u32; 3], kernel: [u32; 3], bank: &KernelBank) -> u64 {
    let voxels = voxels_of(dims);
    let padded = [
        dims[0] + kernel[0] - 1,
        dims[1] + kernel[1] - 1,
        dims[2] + kernel[2] - 1,
    ];
    let stride = padded[0] + BLOCK;
    let padded_voxels = u64::from(stride) * u64::from(padded[1]) * u64::from(padded[2]);
    let taps = (bank.values().len() as u64 * 4).max(16);
    let bases = (u64::from(padded[2]) * 4).max(4);
    voxels * 4 * 5 + padded_voxels * 4 + taps + bases + size_of::<Dims>() as u64
}

fn pad_dispatch(padded: [u32; 3]) -> [u32; 3] {
    [
        padded[0].div_ceil(WORKGROUP[0]),
        padded[1].div_ceil(WORKGROUP[1]),
        padded[2].div_ceil(WORKGROUP[2]),
    ]
}

fn convolution_dispatch(dims: [u32; 3]) -> [u32; 3] {
    [
        dims[0].div_ceil(BLOCK).div_ceil(WORKGROUP[0]),
        dims[1].div_ceil(WORKGROUP[1]),
        dims[2].div_ceil(WORKGROUP[2]),
    ]
}

fn voxels_of(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}

fn retryable(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("graphics memory")
        || detail.contains("out of memory")
        || detail.contains("allocation")
        || detail.contains("device limit")
        || detail.contains("buffer")
}

fn mirror(value: i32, limit: u32) -> u32 {
    if limit <= 1 {
        return 0;
    }
    let span = limit as i32;
    let mut mirrored = value;
    if mirrored < 0 {
        mirrored = -mirrored;
    } else if mirrored >= span {
        mirrored = 2 * (span - 1) - mirrored;
    }
    mirrored.clamp(0, span - 1) as u32
}
