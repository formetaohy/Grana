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

#[cfg(test)]
mod tests {
    use grana_base::exec::Cancel;
    use grana_core::Spacing;
    use grana_optics::{Kernel, MeasuredPsf};

    use super::*;

    fn reflect_index(v: i32, n: i32) -> i32 {
        if n <= 1 {
            return 0;
        }
        let period = 2 * n;
        let mut r = v % period;
        if r < 0 {
            r += period;
        }
        if r >= n {
            r = period - 1 - r;
        }
        r
    }

    fn floor_div(a: i32, b: i32) -> i32 {
        let q = a / b;
        if a % b != 0 && (a < 0) != (b < 0) {
            return q - 1;
        }
        q
    }

    fn origins(s: i32, n: i32, k: i32) -> Vec<i32> {
        let c = k / 2;
        let lo = -(k - 1 - c);
        let hi = n - 1 + c;
        let period = 2 * n;
        let mut out = Vec::new();
        for family in 0..2 {
            let base = if family == 0 { s } else { -s - 1 };
            let mut m = base + (floor_div(lo - base, period) - 1) * period;
            while m < lo {
                m += period;
            }
            while m <= hi {
                out.push(m);
                m += period;
            }
        }
        out
    }

    fn layer_index(band: u32, layers: u32, first: u32, z: i32) -> u32 {
        ((first as i32 + z).max(0) as u32 / band.max(1)).min(layers - 1)
    }

    fn cpu_blur(src: &[f32], dims: [u32; 3], bank: &KernelBank, first: u32) -> Vec<f32> {
        let (nx, ny, nz) = (dims[0] as i32, dims[1] as i32, dims[2] as i32);
        let kd = bank.dims();
        let (kx, ky, kz) = (kd[0] as i32, kd[1] as i32, kd[2] as i32);
        let (cx, cy, cz) = (kx / 2, ky / 2, kz / 2);
        let idx = |x: i32, y: i32, z: i32| (x + nx * (y + ny * z)) as usize;
        let mut out = vec![0.0f32; src.len()];
        for qz in 0..nz {
            for qy in 0..ny {
                for qx in 0..nx {
                    let mut sum = 0.0f32;
                    if qx >= cx
                        && qx + cx < nx
                        && qy >= cy
                        && qy + cy < ny
                        && qz >= cz
                        && qz + cz < nz
                    {
                        for tz in 0..kz {
                            for ty in 0..ky {
                                for tx in 0..kx {
                                    let sx = qx - (tx - cx);
                                    let sy = qy - (ty - cy);
                                    let sz = qz - (tz - cz);
                                    let w = bank.taps(layer_index(
                                        bank.band(),
                                        bank.layers(),
                                        first,
                                        sz,
                                    ))[tx as usize
                                        + kd[0] as usize
                                            * (ty as usize + kd[1] as usize * tz as usize)];
                                    sum += w * src[idx(sx, sy, sz)];
                                }
                            }
                        }
                    } else {
                        for tz in 0..kz {
                            for ty in 0..ky {
                                for tx in 0..kx {
                                    let sx = reflect_index(qx - (tx - cx), nx);
                                    let sy = reflect_index(qy - (ty - cy), ny);
                                    let sz = reflect_index(qz - (tz - cz), nz);
                                    let w = bank.taps(layer_index(
                                        bank.band(),
                                        bank.layers(),
                                        first,
                                        sz,
                                    ))[tx as usize
                                        + kd[0] as usize
                                            * (ty as usize + kd[1] as usize * tz as usize)];
                                    sum += w * src[idx(sx, sy, sz)];
                                }
                            }
                        }
                    }
                    out[idx(qx, qy, qz)] = sum;
                }
            }
        }
        out
    }

    fn cpu_adjoint(
        ratio: &[f32],
        dims: [u32; 3],
        bank: &KernelBank,
        first: u32,
    ) -> (Vec<f32>, Vec<f32>) {
        let (nx, ny, nz) = (dims[0] as i32, dims[1] as i32, dims[2] as i32);
        let kd = bank.dims();
        let (kx, ky, kz) = (kd[0] as i32, kd[1] as i32, kd[2] as i32);
        let (cx, cy, cz) = (kx / 2, ky / 2, kz / 2);
        let idx = |x: i32, y: i32, z: i32| (x + nx * (y + ny * z)) as usize;
        let mut corr = vec![0.0f32; ratio.len()];
        let mut norm = vec![0.0f32; ratio.len()];
        for sz in 0..nz {
            for sy in 0..ny {
                for sx in 0..nx {
                    let taps = bank.taps(layer_index(bank.band(), bank.layers(), first, sz));
                    let mut c = 0.0f32;
                    let mut n = 0.0f32;
                    if sx >= cx
                        && sx + cx < nx
                        && sy >= cy
                        && sy + cy < ny
                        && sz >= cz
                        && sz + cz < nz
                    {
                        for tz in 0..kz {
                            for ty in 0..ky {
                                for tx in 0..kx {
                                    let qx = sx + (tx - cx);
                                    let qy = sy + (ty - cy);
                                    let qz = sz + (tz - cz);
                                    let w = taps[tx as usize
                                        + kd[0] as usize
                                            * (ty as usize + kd[1] as usize * tz as usize)];
                                    c += w * ratio[idx(qx, qy, qz)];
                                    n += w;
                                }
                            }
                        }
                    } else {
                        let xs = origins(sx, nx, kx);
                        let ys = origins(sy, ny, ky);
                        let zs = origins(sz, nz, kz);
                        for &mz in &zs {
                            for &my in &ys {
                                for &mx in &xs {
                                    for tz in 0..kz {
                                        let qz = mz + tz - cz;
                                        if qz < 0 || qz >= nz {
                                            continue;
                                        }
                                        for ty in 0..ky {
                                            let qy = my + ty - cy;
                                            if qy < 0 || qy >= ny {
                                                continue;
                                            }
                                            for tx in 0..kx {
                                                let qx = mx + tx - cx;
                                                if qx < 0 || qx >= nx {
                                                    continue;
                                                }
                                                let w = taps[tx as usize
                                                    + kd[0] as usize
                                                        * (ty as usize
                                                            + kd[1] as usize * tz as usize)];
                                                c += w * ratio[idx(qx, qy, qz)];
                                                n += w;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    corr[idx(sx, sy, sz)] = c;
                    norm[idx(sx, sy, sz)] = n;
                }
            }
        }
        (corr, norm)
    }

    fn cpu_rl(src: &[f32], dims: [u32; 3], bank: &KernelBank, first: u32, iters: u32) -> Vec<f32> {
        let mut x = src.to_vec();
        for _ in 0..iters {
            let b = cpu_blur(&x, dims, bank, first);
            let ratio = src
                .iter()
                .zip(&b)
                .map(|(&y, &bx)| y / bx.max(1e-20))
                .collect::<Vec<_>>();
            let (c, n) = cpu_adjoint(&ratio, dims, bank, first);
            x = x
                .iter()
                .zip(&c)
                .zip(&n)
                .map(|((&xi, &ci), &ni)| xi * ci / ni.max(1e-20))
                .collect();
        }
        x
    }

    fn rel_err(a: &[f32], b: &[f32]) -> f32 {
        let mut diff = 0.0f32;
        let mut peak = 0.0f32;
        for (&x, &y) in a.iter().zip(b) {
            diff = diff.max((x - y).abs());
            peak = peak.max(x.abs()).max(y.abs());
        }
        diff / peak.max(1e-12)
    }

    fn pearson(a: &[f32], b: &[f32]) -> f64 {
        let n = a.len() as f64;
        let ma = a.iter().map(|&v| v as f64).sum::<f64>() / n;
        let mb = b.iter().map(|&v| v as f64).sum::<f64>() / n;
        let mut num = 0.0;
        let mut da = 0.0;
        let mut db = 0.0;
        for (&x, &y) in a.iter().zip(b) {
            let u = x as f64 - ma;
            let v = y as f64 - mb;
            num += u * v;
            da += u * u;
            db += v * v;
        }
        num / (da * db).sqrt()
    }

    fn spill(dims: [u32; 3], values: &[f32]) -> Spill {
        let mut s = Spill::create(dims).unwrap();
        s.write_region([0, 0, 0], dims, values).unwrap();
        s
    }

    fn apply(rows: [[f32; 3]; 3], off: [f32; 3], p: [f32; 3]) -> [f32; 3] {
        [
            rows[0][0] * p[0] + rows[0][1] * p[1] + rows[0][2] * p[2] + off[0],
            rows[1][0] * p[0] + rows[1][1] * p[1] + rows[1][2] * p[2] + off[1],
            rows[2][0] * p[0] + rows[2][1] * p[1] + rows[2][2] * p[2] + off[2],
        ]
    }

    fn gpu_available() -> bool {
        match Restorer::graphics() {
            Ok(_) => true,
            Err(error)
                if error.contains("no graphics adapter")
                    || error.contains("cannot stream packed volume bricks") =>
            {
                eprintln!("skipping GPU restoration test: {error}");
                false
            }
            Err(error) => panic!("restoration graphics failed to initialize: {error}"),
        }
    }

    #[test]
    fn rl_matches_cpu_and_tiling() {
        if !gpu_available() {
            return;
        }
        let dims = [19u32, 17, 11];
        let n = (dims[0] * dims[1] * dims[2]) as usize;
        let src = (0..n)
            .map(|i| 200.0 + ((i * 37) % 700) as f32)
            .collect::<Vec<_>>();
        let kd = [7u32, 7, 5];
        let kv = (kd[0] * kd[1] * kd[2]) as usize;
        let kernels = (0..2)
            .map(|l| {
                let raw = (0..kv)
                    .map(|i| {
                        let z = (i / 49) as f32 - 2.0;
                        0.5 + ((i * 13 + l * 7) % 19) as f32
                            + 40.0 * (-(z - if l == 0 { 0.7 } else { -0.9 }).powi(2)).exp()
                    })
                    .collect::<Vec<f32>>();
                Kernel::from_values(kd, raw)
            })
            .collect::<Vec<_>>();
        let single_bank = MeasuredPsf::new(Spacing::new(1.0, 1.0, 1.0), vec![kernels[0].clone()])
            .bank(Spacing::new(1.0, 1.0, 1.0), 11);
        let bank = MeasuredPsf::new(Spacing::new(1.0, 1.0, 1.0), kernels)
            .bank(Spacing::new(1.0, 1.0, 1.0), 11);
        let cancel = Cancel::new();
        let restorer = Restorer::graphics().unwrap();
        for it in [1u32, 12] {
            let gpu = restorer
                .restore_batch(
                    &bank,
                    &[Job {
                        dims,
                        source: &src,
                        first_plane: 2,
                        iterations: it,
                    }],
                    &cancel,
                )
                .unwrap()
                .pop()
                .unwrap();
            let cpu = cpu_rl(&src, dims, &bank, 2, it);
            assert!(
                rel_err(&gpu, &cpu) < 1.0e-5,
                "restore_batch diverged from cpu at {it}: {}",
                rel_err(&gpu, &cpu)
            );
        }
        let grid = JointGrid::new(dims, [0.2, 0.2, 0.5], [0.0; 3]);
        let view = JointView::new(
            dims,
            [0.2, 0.2, 0.5],
            src.as_slice(),
            &bank,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
        );
        let run_edge = |edge: u32| {
            let mut gpu = gpu::Gpu::new().unwrap();
            let mut progress = |_d: u32, _t: u32| {};
            let mut state = |_i: u32, _s: &Spill| -> Result<(), String> { Ok(()) };
            let mut sink = JointSink::new(&mut progress, &mut state);
            gpu.joint_restore(
                &grid,
                spill(dims, &src),
                std::slice::from_ref(&view),
                &cancel,
                gpu::JointRun {
                    iterations: 15,
                    tikhonov: 0.0,
                    tile: Some(edge),
                    start: 0,
                    budget: 1 << 30,
                    memory: None,
                },
                &mut sink,
            )
            .unwrap()
            .state()
            .read_region([0, 0, 0], dims)
            .unwrap()
        };
        let large = run_edge(64);
        let small = run_edge(8);
        let single = restorer
            .restore_batch(
                &bank,
                &[Job {
                    dims,
                    source: &src,
                    first_plane: 0,
                    iterations: 15,
                }],
                &cancel,
            )
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            rel_err(&large, &single) < 1.0e-5,
            "identity joint vs single: {}",
            rel_err(&large, &single)
        );
        assert!(
            rel_err(&small, &large) < 1.0e-5,
            "edge 8 vs edge 64: {}",
            rel_err(&small, &large)
        );

        let single_cpu = cpu_rl(&src, dims, &single_bank, 0, 4);
        let mut chunked = gpu::Gpu::new().unwrap();
        chunked.limits = gpu::schedule::Limits {
            max_voxels: 3072,
            max_work: 300_000,
            in_flight_work: 1_500_000,
        };
        let chunked_single = chunked
            .restore_batch(
                &single_bank,
                &[Job {
                    dims,
                    source: &src,
                    first_plane: 0,
                    iterations: 4,
                }],
                &cancel,
            )
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            rel_err(&chunked_single, &single_cpu) < 1.0e-5,
            "chunked single-layer restore diverged from cpu: {}",
            rel_err(&chunked_single, &single_cpu)
        );
        let view_single = JointView::new(
            dims,
            [0.2, 0.2, 0.5],
            src.as_slice(),
            &single_bank,
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [0.0; 3],
        );
        let run_joint = |gpu: &mut gpu::Gpu, edge: u32| {
            let mut progress = |_d: u32, _t: u32| {};
            let mut state = |_i: u32, _s: &Spill| -> Result<(), String> { Ok(()) };
            let mut sink = JointSink::new(&mut progress, &mut state);
            gpu.joint_restore(
                &grid,
                spill(dims, &src),
                std::slice::from_ref(&view_single),
                &cancel,
                gpu::JointRun {
                    iterations: 5,
                    tikhonov: 0.0,
                    tile: Some(edge),
                    start: 0,
                    budget: 1 << 30,
                    memory: None,
                },
                &mut sink,
            )
            .unwrap()
            .state()
            .read_region([0, 0, 0], dims)
            .unwrap()
        };
        let mut plain_gpu = gpu::Gpu::new().unwrap();
        let plain_joint = run_joint(&mut plain_gpu, 64);
        let chunked_joint = run_joint(&mut chunked, 6);
        let single5 = restorer
            .restore_batch(
                &single_bank,
                &[Job {
                    dims,
                    source: &src,
                    first_plane: 0,
                    iterations: 5,
                }],
                &cancel,
            )
            .unwrap()
            .pop()
            .unwrap();
        assert!(
            rel_err(&plain_joint, &single5) < 1.0e-5,
            "single-layer joint vs restore_batch: {}",
            rel_err(&plain_joint, &single5)
        );
        assert!(
            rel_err(&chunked_joint, &plain_joint) < 1.0e-5,
            "chunked single-layer joint vs whole-box joint: {}",
            rel_err(&chunked_joint, &plain_joint)
        );
    }

    #[test]
    fn joint_multiview_recovers_groundtruth() {
        if !gpu_available() {
            return;
        }
        let dims = [28u32, 24, 12];
        let (nx, ny, nz) = (dims[0] as i32, dims[1] as i32, dims[2] as i32);
        let n = (nx * ny * nz) as usize;
        let sp = [0.2f32, 0.2, 0.5];
        let origin = [0.0f32, 0.0, 0.0];
        let mut gt = vec![50.0f32; n];
        let blobs = [
            ([0.6f32, 0.5, 0.5], [0.6f32, 0.5, 0.8], 4000.0f32),
            ([0.3, 0.62, 0.4], [0.4, 0.6, 0.7], 6500.0),
            ([0.68, 0.32, 0.55], [0.5, 0.4, 0.6], 5200.0),
        ];
        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    let px = (x as f32 + 0.5) / nx as f32;
                    let py = (y as f32 + 0.5) / ny as f32;
                    let pz = (z as f32 + 0.5) / nz as f32;
                    let mut v =
                        gt[x as usize + nx as usize * (y as usize + ny as usize * z as usize)];
                    for (c, s, amp) in &blobs {
                        let d2 = ((px - c[0]) / s[0]).powi(2)
                            + ((py - c[1]) / s[1]).powi(2)
                            + ((pz - c[2]) / s[2]).powi(2);
                        v += amp * (-0.5 * d2 * 25.0).exp();
                    }
                    gt[x as usize + nx as usize * (y as usize + ny as usize * z as usize)] = v;
                }
            }
        }
        let kd = [11u32, 11, 7];
        let kernels = (0..2)
            .map(|l| {
                let mut raw = Vec::new();
                for z in 0..kd[2] {
                    for y in 0..kd[1] {
                        for x in 0..kd[0] {
                            let dz = (z as f32 - (kd[2] / 2) as f32) / (0.7 + 0.25 * l as f32);
                            let dxy2 = ((x as f32 - (kd[0] / 2) as f32).powi(2)
                                + (y as f32 - (kd[1] / 2) as f32).powi(2))
                                / (1.3f32 + 0.2 * l as f32).powi(2);
                            raw.push((-0.5 * (dz * dz + dxy2)).exp());
                        }
                    }
                }
                Kernel::from_values(kd, raw)
            })
            .collect::<Vec<_>>();
        let bank = MeasuredPsf::new(Spacing::new(sp[0], sp[1], sp[2]), kernels)
            .bank(Spacing::new(sp[0], sp[1], sp[2]), nz as u32);

        let angle = 0.45f32;
        let (s, c) = angle.sin_cos();
        let r_b = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
        let rt_b = [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]];
        let off_b = [-1.1f32, 0.7, 0.35];
        let center = [2.8f32, 2.4, 3.0];
        let c_rot = apply(r_b, [0.0; 3], center);
        let foff_b = [
            off_b[0] + center[0] - c_rot[0],
            off_b[1] + center[1] - c_rot[1],
            off_b[2] + center[2] - c_rot[2],
        ];
        let if0 = apply(rt_b, [0.0; 3], [foff_b[0], foff_b[1], foff_b[2]]);
        let ioff_b = [-if0[0], -if0[1], -if0[2]];

        let off_a = [0.31f32, -0.17, 0.23];
        let foff_a = [-off_a[0], -off_a[1], -off_a[2]];
        let specs = [
            (
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                foff_a,
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                off_a,
            ),
            (r_b, foff_b, rt_b, ioff_b),
        ];

        let mut meas_list = Vec::new();
        for (_, _, inv, ioff) in &specs {
            let mut proj = vec![0.0f32; n];
            for (v, proj_slot) in proj.iter_mut().enumerate() {
                let vx = (v as i32 % nx) as f32;
                let vy = ((v as i32 / nx) % ny) as f32;
                let vz = (v as i32 / (nx * ny)) as f32;
                let wv = [(vx + 0.5) * sp[0], (vy + 0.5) * sp[1], (vz + 0.5) * sp[2]];
                let ws = apply(*inv, *ioff, wv);
                let pos = [
                    (ws[0] - origin[0]) / sp[0] - 0.5,
                    (ws[1] - origin[1]) / sp[1] - 0.5,
                    (ws[2] - origin[2]) / sp[2] - 0.5,
                ];
                let base = [
                    pos[0].floor() as i32,
                    pos[1].floor() as i32,
                    pos[2].floor() as i32,
                ];
                for oz in 0..2 {
                    for oy in 0..2 {
                        for ox in 0..2 {
                            let cell = [base[0] + ox, base[1] + oy, base[2] + oz];
                            if cell[0] < 0
                                || cell[1] < 0
                                || cell[2] < 0
                                || cell[0] >= nx
                                || cell[1] >= ny
                                || cell[2] >= nz
                            {
                                continue;
                            }
                            let w = (1.0 - (pos[0] - cell[0] as f32).abs()).max(0.0)
                                * (1.0 - (pos[1] - cell[1] as f32).abs()).max(0.0)
                                * (1.0 - (pos[2] - cell[2] as f32).abs()).max(0.0);
                            *proj_slot += w * gt[cell[0] as usize
                                + nx as usize
                                    * (cell[1] as usize + ny as usize * cell[2] as usize)];
                        }
                    }
                }
            }
            meas_list.push(cpu_blur(&proj, dims, &bank, 0));
        }

        let joint_views = specs
            .iter()
            .zip(&meas_list)
            .map(|((fwd, foff, inv, ioff), meas)| {
                JointView::new(dims, sp, meas.as_slice(), &bank, *fwd, *foff, *inv, *ioff)
            })
            .collect::<Vec<_>>();

        let mean = gt.iter().sum::<f32>() / n as f32;
        let init = vec![mean; n];
        let mse_of = |v: &[f32]| {
            v.iter()
                .zip(&gt)
                .map(|(&a, &b)| (a - b).powi(2))
                .sum::<f32>()
                / n as f32
        };

        let ones = vec![1.0f32; n];
        let norm_views = specs
            .iter()
            .map(|_| cpu_adjoint(&ones, dims, &bank, 0).1)
            .collect::<Vec<_>>();
        let mut cpu_x = init.clone();
        for _ in 0..20 {
            let mut num = vec![0.0f32; n];
            let mut den = vec![0.0f32; n];
            for (vi, (_, _, inv, ioff)) in specs.iter().enumerate() {
                let c_v = {
                    let mut proj = vec![0.0f32; n];
                    for (v, proj_slot) in proj.iter_mut().enumerate() {
                        let vx = (v as i32 % nx) as f32;
                        let vy = ((v as i32 / nx) % ny) as f32;
                        let vz = (v as i32 / (nx * ny)) as f32;
                        let wv = [(vx + 0.5) * sp[0], (vy + 0.5) * sp[1], (vz + 0.5) * sp[2]];
                        let ws = apply(*inv, *ioff, wv);
                        let pos = [
                            (ws[0] - origin[0]) / sp[0] - 0.5,
                            (ws[1] - origin[1]) / sp[1] - 0.5,
                            (ws[2] - origin[2]) / sp[2] - 0.5,
                        ];
                        let base = [
                            pos[0].floor() as i32,
                            pos[1].floor() as i32,
                            pos[2].floor() as i32,
                        ];
                        for oz in 0..2 {
                            for oy in 0..2 {
                                for ox in 0..2 {
                                    let cell = [base[0] + ox, base[1] + oy, base[2] + oz];
                                    if cell[0] < 0
                                        || cell[1] < 0
                                        || cell[2] < 0
                                        || cell[0] >= nx
                                        || cell[1] >= ny
                                        || cell[2] >= nz
                                    {
                                        continue;
                                    }
                                    let w = (1.0 - (pos[0] - cell[0] as f32).abs()).max(0.0)
                                        * (1.0 - (pos[1] - cell[1] as f32).abs()).max(0.0)
                                        * (1.0 - (pos[2] - cell[2] as f32).abs()).max(0.0);
                                    *proj_slot += w * cpu_x[cell[0] as usize
                                        + nx as usize
                                            * (cell[1] as usize + ny as usize * cell[2] as usize)];
                                }
                            }
                        }
                    }
                    let b = cpu_blur(&proj, dims, &bank, 0);
                    let ratio = meas_list[vi]
                        .iter()
                        .zip(&b)
                        .map(|(&y, &bx)| y / bx.max(1e-20))
                        .collect::<Vec<_>>();
                    cpu_adjoint(&ratio, dims, &bank, 0).0
                };
                let n_norm = &norm_views[vi];
                for v in 0..n {
                    let vx = (v as i32 % nx) as f32;
                    let vy = ((v as i32 / nx) % ny) as f32;
                    let vz = (v as i32 / (nx * ny)) as f32;
                    let wv = [(vx + 0.5) * sp[0], (vy + 0.5) * sp[1], (vz + 0.5) * sp[2]];
                    let ws = apply(*inv, *ioff, wv);
                    let pos = [
                        (ws[0] - origin[0]) / sp[0] - 0.5,
                        (ws[1] - origin[1]) / sp[1] - 0.5,
                        (ws[2] - origin[2]) / sp[2] - 0.5,
                    ];
                    let base = [
                        pos[0].floor() as i32,
                        pos[1].floor() as i32,
                        pos[2].floor() as i32,
                    ];
                    for oz in 0..2 {
                        for oy in 0..2 {
                            for ox in 0..2 {
                                let cell = [base[0] + ox, base[1] + oy, base[2] + oz];
                                if cell[0] < 0
                                    || cell[1] < 0
                                    || cell[2] < 0
                                    || cell[0] >= nx
                                    || cell[1] >= ny
                                    || cell[2] >= nz
                                {
                                    continue;
                                }
                                let wt = (1.0 - (pos[0] - cell[0] as f32).abs()).max(0.0)
                                    * (1.0 - (pos[1] - cell[1] as f32).abs()).max(0.0)
                                    * (1.0 - (pos[2] - cell[2] as f32).abs()).max(0.0);
                                let ci = cell[0] as usize
                                    + nx as usize
                                        * (cell[1] as usize + ny as usize * cell[2] as usize);
                                num[ci] += wt * c_v[v];
                                den[ci] += wt * n_norm[v];
                            }
                        }
                    }
                }
            }
            for i in 0..n {
                if den[i] > 1.0e-12 {
                    cpu_x[i] *= num[i] / den[i];
                }
            }
        }

        let mut gpu = gpu::Gpu::new().unwrap();
        let cancel = Cancel::new();
        let grid = JointGrid::new(dims, sp, origin);
        let mut snapshots = std::collections::HashMap::new();
        let mut progress = |_d: u32, _t: u32| {};
        let mut state = |it: u32, s: &Spill| -> Result<(), String> {
            if matches!(it, 10 | 20) {
                snapshots.insert(it, s.read_region([0, 0, 0], dims)?);
            }
            Ok(())
        };
        let mut sink = JointSink::new(&mut progress, &mut state);
        let out = gpu
            .joint_restore(
                &grid,
                spill(dims, &init),
                &joint_views,
                &cancel,
                gpu::JointRun {
                    iterations: 60,
                    tikhonov: 0.0,
                    tile: Some(16),
                    start: 0,
                    budget: 1 << 30,
                    memory: None,
                },
                &mut sink,
            )
            .unwrap()
            .into_state();
        snapshots.insert(60, out.read_region([0, 0, 0], dims).unwrap());

        let m_init = mse_of(&init);
        let m10 = mse_of(&snapshots[&10]);
        let m20 = mse_of(&snapshots[&20]);
        let m60 = mse_of(&snapshots[&60]);
        let c60 = pearson(&snapshots[&60], &gt);
        eprintln!(
            "joint mv mse: init={m_init:.0} it10={m10:.0} it20={m20:.0} it60={m60:.0} | corr60={c60:.4} gpu20-vs-cpu20 rel={:.3e}",
            rel_err(&snapshots[&20], &cpu_x)
        );
        assert!(
            m10 < m_init * 0.6 && m20 < m10 && m60 < m20,
            "mse must fall monotonically"
        );
        assert!(c60 > 0.85, "gt correlation too low: {c60}");
        assert!(
            rel_err(&snapshots[&20], &cpu_x) < 1.0e-4,
            "gpu vs cpu joint rel err: {}",
            rel_err(&snapshots[&20], &cpu_x)
        );
    }
}
