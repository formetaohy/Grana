mod gpu;
mod tile;

use std::sync::OnceLock;

use grana_optics::KernelBank;
use grana_sync::Mutex;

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
        kernel_dims: [u32; 3],
        kernel: &'a [f32],
        forward: [[f32; 3]; 3],
        forward_offset: [f32; 3],
        inverse: [[f32; 3]; 3],
        inverse_offset: [f32; 3],
    ) -> Self {
        let pixels = pixels.into();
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
            kernel.len() as u64,
            u64::from(kernel_dims[0]) * u64::from(kernel_dims[1]) * u64::from(kernel_dims[2]),
            "a joint view kernel holds every tap of its extent"
        );
        assert!(
            spacing
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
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
            kernel,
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

    pub fn restore(
        &self,
        dims: [u32; 3],
        source: &[f32],
        bank: &KernelBank,
        first_plane: u32,
        iterations: u32,
        cancel: &grana_exec::Cancel,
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
        cancel: &grana_exec::Cancel,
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
        let _ = grana_gpu::relieve(grana_gpu::Consumer::Restore);
        if cancel.cancelled() {
            return Err("the deconvolution was cancelled".to_string());
        }
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        let outcome = grana_gpu::attributed(grana_gpu::Consumer::Restore, || {
            let mut graphics = self
                .graphics
                .lock()
                .map_err(|_| "the restore graphics lock was poisoned".to_string())?;
            let outcome = graphics.restore_batch(bank, jobs, cancel);
            graphics.clear_pool();
            outcome
        });
        let pressure = grana_gpu::relieve(grana_gpu::Consumer::Restore);
        match (outcome, pressure) {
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
        initial: Vec<f32>,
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
        let _ = grana_gpu::relieve(grana_gpu::Consumer::Restore);
        let outcome = grana_gpu::attributed(grana_gpu::Consumer::Restore, || {
            self.graphics
                .lock()
                .map_err(|_| "the restore graphics lock was poisoned".to_string())?
                .joint_restore(
                    shared,
                    initial,
                    views,
                    cancel,
                    gpu::JointRun {
                        iterations,
                        tikhonov,
                        tile: None,
                    },
                )
        });
        let pressure = grana_gpu::relieve(grana_gpu::Consumer::Restore);
        match (outcome, pressure) {
            (Ok(restored), None) => Ok(restored),
            (Ok(_), Some(report)) => Err(format!(
                "the multi-view deconvolution ran out of graphics memory: {}",
                report.detail
            )),
            (Err(detail), _) => Err(detail),
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn joint_restore_tiled(
        &self,
        shared: &JointGrid,
        initial: Vec<f32>,
        views: &[JointView<'_>],
        iterations: u32,
        tikhonov: f32,
        cancel: &grana_exec::Cancel,
        edge: u32,
    ) -> Result<Vec<f32>, String> {
        self.graphics
            .lock()
            .map_err(|_| "the restore graphics lock was poisoned".to_string())?
            .joint_restore(
                shared,
                initial,
                views,
                cancel,
                gpu::JointRun {
                    iterations,
                    tikhonov,
                    tile: Some(edge),
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stream {
        values: Vec<f32>,
        dims: [u32; 3],
        reads: std::sync::atomic::AtomicUsize,
    }

    impl Stream {
        fn new(values: Vec<f32>, dims: [u32; 3]) -> Self {
            Self {
                values,
                dims,
                reads: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        fn reads(&self) -> usize {
            self.reads.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    impl JointSource for Stream {
        fn read(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String> {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let [vx, vy, _] = self.dims;
            let [dx, dy, dz] = dims;
            let mut held = vec![0.0f32; voxels_of(dims) as usize];
            for z in 0..dz as usize {
                for y in 0..dy as usize {
                    let row = origin[0] as usize
                        + vx as usize
                            * ((origin[1] as usize + y) + vy as usize * (origin[2] as usize + z));
                    let local = dx as usize * (y + dy as usize * z);
                    held[local..local + dx as usize]
                        .copy_from_slice(&self.values[row..row + dx as usize]);
                }
            }
            Ok(held)
        }
    }

    struct Volume {
        dims: [u32; 3],
        spacing: [f32; 3],
        kernel_dims: [u32; 3],
        kernel: Vec<f32>,
        forward: [[f32; 3]; 3],
        forward_offset: [f32; 3],
    }

    fn inverted(forward: [[f32; 3]; 3], offset: [f32; 3]) -> ([[f32; 3]; 3], [f32; 3]) {
        let det = forward[0][0] * (forward[1][1] * forward[2][2] - forward[1][2] * forward[2][1])
            - forward[0][1] * (forward[1][0] * forward[2][2] - forward[1][2] * forward[2][0])
            + forward[0][2] * (forward[1][0] * forward[2][1] - forward[1][1] * forward[2][0]);
        let inv = 1.0 / det;
        let matrix = [
            [
                (forward[1][1] * forward[2][2] - forward[1][2] * forward[2][1]) * inv,
                (forward[0][2] * forward[2][1] - forward[0][1] * forward[2][2]) * inv,
                (forward[0][1] * forward[1][2] - forward[0][2] * forward[1][1]) * inv,
            ],
            [
                (forward[1][2] * forward[2][0] - forward[1][0] * forward[2][2]) * inv,
                (forward[0][0] * forward[2][2] - forward[0][2] * forward[2][0]) * inv,
                (forward[0][2] * forward[1][0] - forward[0][0] * forward[1][2]) * inv,
            ],
            [
                (forward[1][0] * forward[2][1] - forward[1][1] * forward[2][0]) * inv,
                (forward[0][1] * forward[2][0] - forward[0][0] * forward[2][1]) * inv,
                (forward[0][0] * forward[1][1] - forward[0][1] * forward[1][0]) * inv,
            ],
        ];
        let inverse_offset = [0, 1, 2].map(|row| {
            -(matrix[row][0] * offset[0] + matrix[row][1] * offset[1] + matrix[row][2] * offset[2])
        });
        (matrix, inverse_offset)
    }

    fn view_of<'a>(volume: &'a Volume, source: &'a Stream, streamed: bool) -> JointView<'a> {
        let (inverse, inverse_offset) = inverted(volume.forward, volume.forward_offset);
        let pixels = if streamed {
            JointPixels::Source(source)
        } else {
            JointPixels::Slice(&source.values)
        };
        JointView::new(
            volume.dims,
            volume.spacing,
            pixels,
            volume.kernel_dims,
            &volume.kernel,
            volume.forward,
            volume.forward_offset,
            inverse,
            inverse_offset,
        )
    }

    #[test]
    fn streaming_tiles_match_the_whole_volume_solver() {
        let Ok(restorer) = Restorer::graphics() else {
            return;
        };
        let cancel = grana_exec::Cancel::default();
        let dims = [10u32, 9, 8];
        let measured: Vec<f32> = (0..voxels_of(dims) as usize)
            .map(|index| 0.05 + (index % 17) as f32 / 19.0)
            .collect();
        let kernel_dims = [5u32, 3, 3];
        let taps = (0..45)
            .map(|index| 1.0 + (index % 7) as f32)
            .collect::<Vec<_>>();
        let total: f32 = taps.iter().sum();
        let kernel: Vec<f32> = taps.into_iter().map(|value| value / total).collect();
        let angle = 0.35f32;
        let rotation = [
            [angle.cos(), -angle.sin(), 0.0],
            [angle.sin(), angle.cos(), 0.0],
            [0.0, 0.0, 1.0],
        ];
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let shared_dims = [11u32, 10, 9];
        let shared = JointGrid::new(shared_dims, [1.2, 0.9, 1.3], [0.4, -0.2, 1.0]);
        let initial: Vec<f32> = (0..voxels_of(shared_dims) as usize)
            .map(|index| 0.2 + (index % 11) as f32 / 13.0)
            .collect();
        let source = Stream::new(measured.clone(), dims);
        let volumes = [
            Volume {
                dims,
                spacing: [1.0, 1.0, 1.0],
                kernel_dims,
                kernel: kernel.clone(),
                forward: identity,
                forward_offset: [0.3, -0.2, 0.1],
            },
            Volume {
                dims,
                spacing: [1.1, 0.9, 1.0],
                kernel_dims,
                kernel: kernel.clone(),
                forward: rotation,
                forward_offset: [2.5, 1.5, 0.3],
            },
        ];
        for streamed in [false, true] {
            let views = volumes
                .iter()
                .map(|volume| view_of(volume, &source, streamed))
                .collect::<Vec<_>>();
            let whole = restorer
                .joint_restore_tiled(&shared, initial.clone(), &views, 4, 0.05, &cancel, 64)
                .expect("the single tile restores");
            let tiled = restorer
                .joint_restore_tiled(&shared, initial.clone(), &views, 4, 0.05, &cancel, 4)
                .expect("the tiled restore runs");
            let mut error = 0.0f32;
            for (left, right) in whole.iter().zip(&tiled) {
                error = error.max((left - right).abs());
            }
            assert!(
                error < 1.0e-5,
                "the streamed tiles match the whole-volume solve (streamed={streamed}): {error}"
            );
        }
    }

    #[test]
    fn streaming_tiles_handle_kernels_larger_than_the_view() {
        let Ok(restorer) = Restorer::graphics() else {
            return;
        };
        let dims = [4u32, 3, 3];
        let values: Vec<f32> = (0..voxels_of(dims) as usize)
            .map(|index| 0.1 + (index % 9) as f32 / 11.0)
            .collect();
        let kernel_dims = [9u32, 7, 7];
        let taps: Vec<f32> = (0..441).map(|index| 1.0 + (index % 5) as f32).collect();
        let total: f32 = taps.iter().sum();
        let kernel: Vec<f32> = taps.into_iter().map(|value| value / total).collect();
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let source = Stream::new(values, dims);
        let view = JointView::new(
            dims,
            [1.0, 1.0, 1.0],
            JointPixels::Source(&source),
            kernel_dims,
            &kernel,
            identity,
            [0.5, 0.2, 0.1],
            identity,
            [-0.5, -0.2, -0.1],
        );
        let shared = JointGrid::new([6, 5, 4], [1.0; 3], [0.0; 3]);
        let initial = vec![0.2f32; voxels_of([6, 5, 4]) as usize];
        let cancel = grana_exec::Cancel::default();
        let whole = restorer
            .joint_restore_tiled(
                &shared,
                initial.clone(),
                std::slice::from_ref(&view),
                2,
                0.1,
                &cancel,
                32,
            )
            .expect("the single tile restores");
        let tiled = restorer
            .joint_restore_tiled(
                &shared,
                initial,
                std::slice::from_ref(&view),
                2,
                0.1,
                &cancel,
                2,
            )
            .expect("the tiled restore runs");
        let error = whole
            .iter()
            .zip(&tiled)
            .map(|(left, right)| (left - right).abs())
            .fold(0.0f32, f32::max);
        assert!(
            error < 1.0e-5,
            "a kernel larger than its view still matches across tiles: {error}"
        );
    }

    #[test]
    fn streaming_source_tiles_decode_once_across_iterations() {
        let Ok(restorer) = Restorer::graphics() else {
            return;
        };
        let dims = [10u32, 9, 8];
        let values: Vec<f32> = (0..voxels_of(dims) as usize)
            .map(|index| 0.05 + (index % 17) as f32 / 19.0)
            .collect();
        let kernel = [0.04f32; 27];
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let source = Stream::new(values, dims);
        let view = JointView::new(
            dims,
            [1.0, 1.0, 1.0],
            JointPixels::Source(&source),
            [3, 3, 3],
            &kernel,
            identity,
            [0.0; 3],
            identity,
            [0.0; 3],
        );
        let shared = JointGrid::new([12, 11, 10], [1.0; 3], [0.0; 3]);
        let initial = vec![0.3f32; voxels_of([12, 11, 10]) as usize];
        let views = [view];
        let planned = crate::tile::plan(&shared, &views, 3);
        let expected = planned
            .tiles
            .iter()
            .filter(|tile| tile.views[0].p.is_some())
            .count();
        assert!(expected > 1, "the fixture spans several source tiles");
        let restored = restorer
            .joint_restore_tiled(
                &shared,
                initial,
                &views,
                6,
                0.05,
                &grana_exec::Cancel::default(),
                3,
            )
            .expect("the tiled restore runs");
        assert!(restored.iter().all(|value| value.is_finite()));
        assert_eq!(
            source.reads(),
            expected,
            "each active source tile decodes once for all six iterations"
        );
    }

    #[test]
    fn a_streamed_view_rejects_negative_intensity() {
        struct Negative;
        impl JointSource for Negative {
            fn read(&self, origin: [u32; 3], dims: [u32; 3]) -> Result<Vec<f32>, String> {
                assert_eq!(origin, [0, 0, 0]);
                let mut values = vec![1.0f32; voxels_of(dims) as usize];
                values[0] = -1.0;
                Ok(values)
            }
        }
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let kernel = [1.0f32; 27];
        let view = JointView::new(
            [2, 2, 2],
            [1.0, 1.0, 1.0],
            JointPixels::Source(&Negative),
            [3, 3, 3],
            &kernel,
            identity,
            [0.0; 3],
            identity,
            [0.0; 3],
        );
        let error = view
            .read_region([0, 0, 0], [2, 2, 2])
            .expect_err("a negative intensity cannot deconvolve");
        assert!(error.contains("negative or non-finite"));
    }
}
