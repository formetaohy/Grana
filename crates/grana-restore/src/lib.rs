mod gpu;

use std::sync::OnceLock;

use grana_optics::KernelBank;
use grana_sync::Mutex;

pub struct Job<'a> {
    pub dims: [u32; 3],
    pub source: &'a [f32],
    pub first_plane: u32,
    pub iterations: u32,
}

#[derive(Clone, Copy)]
pub struct JointGrid {
    pub dims: [u32; 3],
    pub spacing: [f32; 3],
    pub origin: [f32; 3],
}

#[derive(Clone, Copy)]
pub struct JointView<'a> {
    pub dims: [u32; 3],
    pub spacing: [f32; 3],
    pub measured: &'a [f32],
    pub kernel_dims: [u32; 3],
    pub kernel: &'a [f32],
    pub forward: [[f32; 3]; 3],
    pub forward_offset: [f32; 3],
    pub inverse: [[f32; 3]; 3],
    pub inverse_offset: [f32; 3],
}

pub fn joint_memory(shared_dims: [u32; 3], views: &[JointView<'_>]) -> u64 {
    let shared = voxels_of(shared_dims) * 4 * 4;
    let mut total = shared.max(16);
    for view in views {
        let voxels = voxels_of(view.dims);
        let padded = [
            view.dims[0] + view.kernel_dims[0] - 1,
            view.dims[1] + view.kernel_dims[1] - 1,
            view.dims[2] + view.kernel_dims[2] - 1,
        ];
        let stride = padded[0] as u64 + 4;
        let padded_bytes = stride * u64::from(padded[1]) * u64::from(padded[2]) * 4;
        total += voxels * 4 * 4
            + padded_bytes
            + (view.kernel.len() as u64 * 4).max(16)
            + gpu::PARAMS_BYTES;
    }
    total
}

fn voxels_of(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}

pub struct Restorer {
    graphics: Mutex<gpu::Gpu>,
}

impl Restorer {
    pub fn shared() -> Result<&'static Self, String> {
        static SHARED: OnceLock<Result<Restorer, String>> = OnceLock::new();
        SHARED
            .get_or_init(Self::graphics)
            .as_ref()
            .map_err(Clone::clone)
    }

    pub fn graphics() -> Result<Self, String> {
        Ok(Self {
            graphics: Mutex::new(gpu::Gpu::new()?),
        })
    }

    pub fn restore(
        &self,
        dims: [u32; 3],
        source: &[f32],
        bank: &KernelBank,
        first_plane: u32,
        iterations: u32,
    ) -> Result<Vec<f32>, String> {
        let jobs = [Job {
            dims,
            source,
            first_plane,
            iterations,
        }];
        let mut restored = self.restore_batch(bank, &jobs)?;
        restored
            .pop()
            .ok_or_else(|| "the deconvolution restored no volume for the single job".to_string())
    }

    pub fn restore_batch(
        &self,
        bank: &KernelBank,
        jobs: &[Job<'_>],
    ) -> Result<Vec<Vec<f32>>, String> {
        for job in jobs {
            assert!(
                job.iterations > 0 && job.iterations <= 1000,
                "richardson-lucy runs a bounded number of iterations"
            );
            assert!(
                job.dims.iter().all(|extent| *extent > 0),
                "a restored volume carries voxels"
            );
            assert_eq!(
                job.source.len(),
                job.dims[0] as usize * job.dims[1] as usize * job.dims[2] as usize,
                "a restored volume holds every requested voxel"
            );
            assert!(
                job.source
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0),
                "a restored volume holds finite nonnegative intensities"
            );
        }
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        self.graphics
            .lock()
            .map_err(|_| "the restore graphics lock was poisoned".to_string())?
            .restore_batch(bank, jobs)
    }

    pub fn joint_restore(
        &self,
        shared: &JointGrid,
        initial: &[f32],
        views: &[JointView<'_>],
        iterations: u32,
        tikhonov: f32,
        cancel: &grana_exec::Cancel,
    ) -> Result<Vec<f32>, String> {
        assert!(
            (1..=1000).contains(&iterations),
            "a joint restoration runs a bounded number of iterations"
        );
        assert!(
            tikhonov.is_finite() && tikhonov >= 0.0,
            "a joint restoration regularizes by a finite non-negative amount"
        );
        assert!(
            shared.dims.iter().all(|extent| *extent > 0),
            "a joint restoration volume carries voxels"
        );
        assert!(
            shared
                .spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
                && shared.origin.iter().all(|value| value.is_finite()),
            "a joint restoration grid carries a finite positive spacing and origin"
        );
        assert_eq!(
            initial.len() as u64,
            voxels_of(shared.dims),
            "a joint restoration initial estimate holds every voxel of the shared volume"
        );
        assert!(
            initial
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0),
            "a joint restoration initial estimate holds finite nonnegative intensities"
        );
        assert!(
            !views.is_empty(),
            "a joint restoration holds at least one view"
        );
        for view in views {
            assert!(
                view.dims.iter().all(|extent| *extent > 0)
                    && view.kernel_dims.iter().all(|extent| *extent > 0),
                "a joint view and its kernel carry voxels"
            );
            assert_eq!(
                view.measured.len() as u64,
                voxels_of(view.dims),
                "a joint view measurement holds every voxel of the view"
            );
            assert_eq!(
                view.kernel.len() as u64,
                u64::from(view.kernel_dims[0])
                    * u64::from(view.kernel_dims[1])
                    * u64::from(view.kernel_dims[2]),
                "a joint view kernel holds every tap of its extent"
            );
            assert!(
                view.spacing
                    .iter()
                    .all(|value| value.is_finite() && *value > 0.0)
                    && view
                        .measured
                        .iter()
                        .all(|value| value.is_finite() && *value >= 0.0)
                    && view.kernel.iter().all(|value| value.is_finite())
                    && view
                        .forward
                        .iter()
                        .flatten()
                        .chain(view.inverse.iter().flatten())
                        .all(|value| value.is_finite())
                    && view
                        .forward_offset
                        .iter()
                        .chain(view.inverse_offset.iter())
                        .all(|value| value.is_finite()),
                "a joint view carries finite geometry and intensities"
            );
        }
        self.graphics
            .lock()
            .map_err(|_| "the restore graphics lock was poisoned".to_string())?
            .joint_restore(shared, initial, views, iterations, tikhonov, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_memory_scales_with_the_shared_volume_and_every_view() {
        let kernel = [0.0f32; 125];
        let measured = [0.0f32; 512];
        let view = JointView {
            dims: [8, 8, 8],
            spacing: [1.0, 1.0, 1.0],
            measured: &measured,
            kernel_dims: [5, 5, 5],
            kernel: &kernel,
            forward: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            forward_offset: [0.0; 3],
            inverse: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            inverse_offset: [0.0; 3],
        };
        let one = joint_memory([8, 8, 8], std::slice::from_ref(&view));
        let two = joint_memory([16, 8, 8], &[view, view]);
        assert!(
            two > one,
            "more views and a larger shared volume need more device memory"
        );
    }
}
