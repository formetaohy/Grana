mod gpu;
mod spill;
mod tile;

pub use spill::Spill;

use std::sync::OnceLock;

use grana_base::sync::Mutex;
use grana_optics::KernelBank;

pub trait JointSource {
    fn read(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String>;
}

#[derive(Clone, Copy)]
pub enum JointPixels<'a> {
    Slice(&'a [f32]),
    Source(&'a dyn JointSource),
}

impl<'a> From<&'a [f32]> for JointPixels<'a> {
    fn from(values: &'a [f32]) -> Self {
        Self::Slice(values)
    }
}

impl<'a> From<&'a dyn JointSource> for JointPixels<'a> {
    fn from(source: &'a dyn JointSource) -> Self {
        Self::Source(source)
    }
}

pub struct Job<'a> {
    pub dims: [u32; 3],
    pub source: &'a [f32],
    pub first_plane: u32,
    pub iterations: u32,
}

pub const DEFAULT_JOINT_BUDGET: u64 = 1 << 30;

#[derive(Clone, Copy, Debug)]
pub struct JointParams {
    pub iterations: u32,
    pub tikhonov: f32,
    pub start: u32,
    pub budget: u64,
    pub memory: Option<u64>,
}

pub type JointProgress<'a> = dyn FnMut(u32, u32) + 'a;

pub type JointState<'a> = dyn FnMut(u32, &Spill) -> Result<(), String> + 'a;

pub type JointRetry<'a> = dyn FnMut(u32, &str) + 'a;

pub type JointPlanned<'a> = dyn FnMut(u32, u64, u64) + 'a;

pub struct JointOutcome {
    state: Spill,
    peak_gpu_bytes: u64,
    retries: u32,
}

impl JointOutcome {
    pub fn state(&self) -> &Spill {
        &self.state
    }

    pub fn into_state(self) -> Spill {
        self.state
    }

    pub fn peak_gpu_bytes(&self) -> u64 {
        self.peak_gpu_bytes
    }

    pub fn retries(&self) -> u32 {
        self.retries
    }
}

pub struct JointSink<'a> {
    pub(crate) progress: &'a mut JointProgress<'a>,
    pub(crate) state: &'a mut JointState<'a>,
    pub(crate) retry: Option<&'a mut JointRetry<'a>>,
    pub(crate) planned: Option<&'a mut JointPlanned<'a>>,
}

impl<'a> JointSink<'a> {
    pub fn new(progress: &'a mut JointProgress<'a>, state: &'a mut JointState<'a>) -> Self {
        Self {
            progress,
            state,
            retry: None,
            planned: None,
        }
    }

    pub fn with_retry(mut self, retry: &'a mut JointRetry<'a>) -> Self {
        self.retry = Some(retry);
        self
    }

    pub fn with_planned(mut self, planned: &'a mut JointPlanned<'a>) -> Self {
        self.planned = Some(planned);
        self
    }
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
    pub(crate) pixels: JointPixels<'a>,
    pub(crate) kernel_dims: [u32; 3],
    pub(crate) kernel: &'a [f32],
    pub(crate) kernel_layers: u32,
    pub(crate) kernel_band: u32,
    pub(crate) kernel_voxels: u32,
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
        pixels: impl Into<JointPixels<'a>>,
        kernel: &'a KernelBank,
        forward: [[f32; 3]; 3],
        forward_offset: [f32; 3],
        inverse: [[f32; 3]; 3],
        inverse_offset: [f32; 3],
    ) -> Self {
        let pixels = pixels.into();
        let kernel_dims = kernel.dims();
        let kernel_voxels = u32::try_from(kernel.voxels())
            .expect("a joint view kernel fits the uniform address space");
        assert!(
            dims.iter().all(|extent| *extent > 0)
                && kernel_dims
                    .iter()
                    .all(|extent| *extent > 0 && extent % 2 == 1),
            "a joint view carries voxels and an odd centred kernel"
        );
        if let JointPixels::Slice(measured) = pixels {
            assert_eq!(
                measured.len() as u64,
                voxels_of(dims),
                "a joint view measurement holds every voxel of the view"
            );
        }
        assert_eq!(
            kernel.values().len() as u64,
            u64::from(kernel_voxels) * u64::from(kernel.layers()),
            "a joint view kernel bank holds every tap of every layer"
        );
        assert!(
            spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
                && kernel.values().iter().all(|value| value.is_finite())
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
        if let JointPixels::Slice(measured) = pixels {
            assert!(
                measured
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0),
                "a joint view carries finite geometry and intensities"
            );
        }
        assert!(
            inverse_of(forward, forward_offset, inverse, inverse_offset),
            "a joint view carries mutually inverse registration affine maps"
        );
        Self {
            dims,
            spacing,
            pixels,
            kernel_dims,
            kernel: kernel.values(),
            kernel_layers: kernel.layers(),
            kernel_band: kernel.band(),
            kernel_voxels,
            forward,
            forward_offset,
            inverse,
            inverse_offset,
        }
    }

    pub(crate) fn read_region(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String> {
        let expected = voxels_of(dims) as usize;
        let values = match self.pixels {
            JointPixels::Slice(values) => {
                let stride_x = self.dims[0] as usize;
                let stride_y = self.dims[1] as usize;
                let mut held = vec![0.0f32; expected];
                let [dx, dy, dz] = dims;
                for z in 0..dz as usize {
                    for y in 0..dy as usize {
                        let row = (origin[0] as usize)
                            + stride_x
                                * ((origin[1] as usize + y) + stride_y * (origin[2] as usize + z));
                        let local = (dx as usize) * (y + dy as usize * z);
                        held[local..local + dx as usize]
                            .copy_from_slice(&values[row..row + dx as usize]);
                    }
                }
                held
            }
            JointPixels::Source(source) => source.read(origin, dims)?,
        };
        if values.len() != expected {
            return Err(format!(
                "a multi-view view yields {} voxels for {expected} requested",
                values.len()
            ));
        }
        if values
            .iter()
            .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err("a multi-view view holds a negative or non-finite intensity".to_string());
        }
        Ok(values)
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

    pub fn allocated_gpu_bytes(&self) -> u64 {
        self.graphics.lock_or_reset(|_| {}).allocated_bytes()
    }

    pub fn restore(
        &self,
        dims: [u32; 3],
        source: &[f32],
        bank: &KernelBank,
        first_plane: u32,
        iterations: u32,
        cancel: &grana_base::exec::Cancel,
    ) -> Result<Vec<f32>, String> {
        let jobs = [Job {
            dims,
            source,
            first_plane,
            iterations,
        }];
        let mut restored = self.restore_batch(bank, &jobs, cancel)?;
        restored
            .pop()
            .ok_or_else(|| "the deconvolution restored no volume for the single job".to_string())
    }

    pub fn restore_batch(
        &self,
        bank: &KernelBank,
        jobs: &[Job<'_>],
        cancel: &grana_base::exec::Cancel,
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
        if cancel.cancelled() {
            return Err("the deconvolution was cancelled".to_string());
        }
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let mut graphics = self
            .graphics
            .lock()
            .map_err(|_| "the restore graphics lock was poisoned".to_string())?;
        let outcome = graphics.restore_batch(bank, jobs, cancel);
        graphics.clear_pool();
        let health = grana_gpu::health();
        match (outcome, health) {
            (Ok(results), None) => Ok(results),
            (Ok(_), Some(report)) => Err(format!(
                "the deconvolution ran out of graphics memory: {}",
                report.detail
            )),
            (Err(detail), _) => Err(detail),
        }
    }

    pub fn joint_restore(
        &self,
        shared: &JointGrid,
        initial: Spill,
        views: &[JointView<'_>],
        params: JointParams,
        sink: JointSink<'_>,
        cancel: &grana_base::exec::Cancel,
    ) -> Result<JointOutcome, String> {
        assert!(
            (1..=1000).contains(&params.iterations),
            "a joint restoration runs a bounded number of iterations"
        );
        assert!(
            params.start <= params.iterations,
            "a joint restoration resumes within its iteration budget"
        );
        assert!(
            params.tikhonov.is_finite() && params.tikhonov >= 0.0,
            "a joint restoration regularizes by a finite non-negative amount"
        );
        assert!(
            params.budget > 0,
            "a joint restoration budgets at least one byte of graphics memory"
        );
        assert!(
            params.memory.is_none_or(|memory| memory > 0),
            "a joint restoration budgets at least one byte of host memory"
        );
        assert_eq!(
            initial.dims(),
            shared.dims,
            "a joint restoration initial estimate holds every voxel of the shared volume"
        );
        initial.validate()?;
        assert!(
            !views.is_empty(),
            "a joint restoration holds at least one view"
        );
        if params.start == params.iterations {
            (sink.progress)(params.iterations, params.iterations);
            return Ok(JointOutcome {
                state: initial,
                peak_gpu_bytes: 0,
                retries: 0,
            });
        }
        let mut sink = sink;
        let outcome = self
            .graphics
            .lock()
            .map_err(|_| "the restore graphics lock was poisoned".to_string())?
            .joint_restore(
                shared,
                initial,
                views,
                cancel,
                gpu::JointRun {
                    iterations: params.iterations,
                    tikhonov: params.tikhonov,
                    tile: None,
                    start: params.start,
                    budget: params.budget,
                    memory: params.memory,
                },
                &mut sink,
            );
        let health = grana_gpu::health();
        match (outcome, health) {
            (Ok(outcome), None) => Ok(outcome),
            (Ok(_), Some(report)) => Err(format!(
                "the multi-view deconvolution ran out of graphics memory: {}",
                report.detail
            )),
            (Err(detail), _) => Err(detail),
        }
    }
}
