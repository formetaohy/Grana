use std::collections::VecDeque;

use grana_base::exec::Cancel;

const CANCELLED: &str = "the deconvolution was cancelled";

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub max_voxels: u64,
    pub max_work: u64,
    pub in_flight_work: u64,
}

impl Limits {
    pub(crate) const DEFAULT: Self = Self {
        max_voxels: 1 << 20,
        max_work: 20_000_000_000,
        in_flight_work: 40_000_000_000,
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Tap {
    pub offset: i32,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SubBox {
    pub origin: [u32; 3],
    pub dims: [u32; 3],
    pub work: u64,
}

pub(crate) fn flat_taps(weights: &[f32], dims: [u32; 3], stride_x: u32, stride_y: u32) -> Vec<Tap> {
    let kx = dims[0] as i32;
    let ky = dims[1] as i32;
    let kz = dims[2] as i32;
    let cx = kx / 2;
    let cy = ky / 2;
    let cz = kz / 2;
    let sx = stride_x as i32;
    let sy = stride_y as i32;
    let mut out = Vec::with_capacity((kx * ky * kz) as usize);
    for tz in 0..kz {
        for ty in 0..ky {
            for tx in 0..kx {
                let tap = (tx + kx * (ty + ky * tz)) as usize;
                let weight = weights[tap];
                if weight == 0.0 {
                    continue;
                }
                let offset = (tx - cx) + sx * ((ty - cy) + sy * (tz - cz));
                out.push(Tap { offset, weight });
            }
        }
    }
    out
}

pub(crate) fn sub_boxes<F>(dims: [u32; 3], limits: Limits, cost: F) -> Vec<SubBox>
where
    F: Fn([u32; 3], [u32; 3]) -> u64,
{
    let mut out = Vec::new();
    push_box([0, 0, 0], dims, limits, &cost, &mut out);
    out
}

fn push_box<F>(origin: [u32; 3], dims: [u32; 3], limits: Limits, cost: &F, out: &mut Vec<SubBox>)
where
    F: Fn([u32; 3], [u32; 3]) -> u64,
{
    let voxels = u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2]);
    let unit_cost = cost(origin, dims).max(1);
    let work = voxels.saturating_mul(unit_cost);
    if (voxels <= limits.max_voxels && work <= limits.max_work) || dims.iter().all(|&d| d <= 1) {
        out.push(SubBox { origin, dims, work });
        return;
    }
    let axis = (0..3).max_by_key(|&index| dims[index]).unwrap_or(0);
    let left = dims[axis] / 2;
    let right = dims[axis] - left;
    let mut origin_right = origin;
    origin_right[axis] += left;
    let mut dims_left = dims;
    dims_left[axis] = left;
    let mut dims_right = dims;
    dims_right[axis] = right;
    push_box(origin, dims_left, limits, cost, out);
    push_box(origin_right, dims_right, limits, cost, out);
}

pub(crate) fn interior_box(
    origin: [u32; 3],
    dims: [u32; 3],
    radius: [u32; 3],
    limit: [u32; 3],
) -> bool {
    (0..3).all(|axis| {
        origin[axis] >= radius[axis] && origin[axis] + dims[axis] - 1 + radius[axis] < limit[axis]
    })
}

pub(crate) struct Pacer {
    pending: VecDeque<(wgpu::SubmissionIndex, u64)>,
    work: u64,
}

impl Pacer {
    pub(crate) fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            work: 0,
        }
    }

    pub(crate) fn track(
        &mut self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        work: u64,
        limit: u64,
        cancel: &Cancel,
    ) -> Result<(), String> {
        self.pending.push_back((submission, work));
        self.work = self.work.saturating_add(work);
        while self.work > limit && self.pending.len() > 1 {
            if cancel.cancelled() {
                return Err(CANCELLED.to_string());
            }
            if let Some((index, done_work)) = self.pending.pop_front() {
                grana_gpu::drain(device, Some(index))?;
                self.work = self.work.saturating_sub(done_work);
            }
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self, device: &wgpu::Device) -> Result<(), String> {
        while let Some((index, done_work)) = self.pending.pop_front() {
            grana_gpu::drain(device, Some(index))?;
            self.work = self.work.saturating_sub(done_work);
        }
        Ok(())
    }
}
