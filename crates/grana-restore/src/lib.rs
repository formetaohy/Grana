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

pub(crate) const BLOCK: u32 = 4;

#[derive(Clone, Copy)]
pub struct JointGrid {
    pub(crate) dims: [u32; 3],
    pub(crate) spacing: [f32; 3],
    pub(crate) origin: [f32; 3],
}

impl JointGrid {
    pub fn new(dims: [u32; 3], spacing: [f32; 3], origin: [f32; 3]) -> Self {
        assert!(
            dims.iter().all(|extent| *extent > 0),
            "a joint restoration grid spans at least one voxel per axis"
        );
        assert!(
            spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
                && origin.iter().all(|value| value.is_finite()),
            "a joint restoration grid carries a finite positive spacing and origin"
        );
        Self {
            dims,
            spacing,
            origin,
        }
    }

    pub fn dims(self) -> [u32; 3] {
        self.dims
    }

    pub fn spacing(self) -> [f32; 3] {
        self.spacing
    }

    pub fn origin(self) -> [f32; 3] {
        self.origin
    }
}

#[derive(Clone, Copy)]
pub struct JointView<'a> {
    pub(crate) dims: [u32; 3],
    pub(crate) spacing: [f32; 3],
    pub(crate) measured: &'a [f32],
    pub(crate) kernel_dims: [u32; 3],
    pub(crate) kernel: &'a [f32],
    pub(crate) forward: [[f32; 3]; 3],
    pub(crate) forward_offset: [f32; 3],
    pub(crate) inverse: [[f32; 3]; 3],
    pub(crate) inverse_offset: [f32; 3],
}

impl<'a> JointView<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        dims: [u32; 3],
        spacing: [f32; 3],
        measured: &'a [f32],
        kernel_dims: [u32; 3],
        kernel: &'a [f32],
        forward: [[f32; 3]; 3],
        forward_offset: [f32; 3],
        inverse: [[f32; 3]; 3],
        inverse_offset: [f32; 3],
    ) -> Self {
        assert!(
            dims.iter().all(|extent| *extent > 0)
                && kernel_dims
                    .iter()
                    .all(|extent| *extent > 0 && extent % 2 == 1),
            "a joint view carries voxels and an odd centred kernel"
        );
        assert_eq!(
            measured.len() as u64,
            voxels_of(dims),
            "a joint view measurement holds every voxel of the view"
        );
        assert_eq!(
            kernel.len() as u64,
            u64::from(kernel_dims[0]) * u64::from(kernel_dims[1]) * u64::from(kernel_dims[2]),
            "a joint view kernel holds every tap of its extent"
        );
        assert!(
            spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
                && measured
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0)
                && kernel.iter().all(|value| value.is_finite())
                && forward
                    .iter()
                    .chain(inverse.iter())
                    .flatten()
                    .all(|value| value.is_finite())
                && forward_offset
                    .iter()
                    .chain(inverse_offset.iter())
                    .all(|value| value.is_finite()),
            "a joint view carries finite geometry and intensities"
        );
        assert!(
            inverse_of(forward, forward_offset, inverse, inverse_offset),
            "a joint view carries mutually inverse registration affine maps"
        );
        Self {
            dims,
            spacing,
            measured,
            kernel_dims,
            kernel,
            forward,
            forward_offset,
            inverse,
            inverse_offset,
        }
    }
}

fn inverse_of(
    forward: [[f32; 3]; 3],
    forward_offset: [f32; 3],
    inverse: [[f32; 3]; 3],
    inverse_offset: [f32; 3],
) -> bool {
    let columns =
        [0, 1, 2].map(|column| [forward[0][column], forward[1][column], forward[2][column]]);
    for (row, inverse_row) in inverse.iter().enumerate() {
        for (column, forward_column) in columns.iter().enumerate() {
            let product = inverse_row
                .iter()
                .zip(forward_column)
                .map(|(left, right)| left * right)
                .sum::<f32>();
            let expected = f32::from(u8::from(row == column));
            if (product - expected).abs() > 1.0e-3 {
                return false;
            }
        }
        let mapped = inverse_row
            .iter()
            .zip(forward_offset)
            .map(|(left, right)| left * right)
            .sum::<f32>()
            + inverse_offset[row];
        if mapped.abs() > 1.0e-3 {
            return false;
        }
    }
    true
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
        let stride = padded[0] as u64 + u64::from(BLOCK);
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
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let view = JointView::new(
            [8, 8, 8],
            [1.0, 1.0, 1.0],
            &measured,
            [5, 5, 5],
            &kernel,
            identity,
            [0.0; 3],
            identity,
            [0.0; 3],
        );
        let one = joint_memory([8, 8, 8], std::slice::from_ref(&view));
        let two = joint_memory([16, 8, 8], &[view, view]);
        assert!(
            two > one,
            "more views and a larger shared volume need more device memory"
        );
    }
}
