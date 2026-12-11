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
}
