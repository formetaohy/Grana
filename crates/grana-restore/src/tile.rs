use crate::{JointGrid, JointView};

const MARGIN: f64 = 0.05;
const CANDIDATES: [u32; 10] = [128, 96, 64, 48, 32, 24, 16, 12, 8, 4];
pub(crate) const PARAMS_BYTES: u64 = 352;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Box3 {
    pub(crate) origin: [u32; 3],
    pub(crate) dims: [u32; 3],
}

impl Box3 {
    pub(crate) fn voxels(self) -> u64 {
        u64::from(self.dims[0]) * u64::from(self.dims[1]) * u64::from(self.dims[2])
    }

    fn far(self) -> [u32; 3] {
        [0, 1, 2].map(|axis| self.origin[axis] + self.dims[axis] - 1)
    }

    fn expand(self, radius: [u32; 3], limit: [u32; 3]) -> Self {
        let mut origin = [0u32; 3];
        let mut dims = [0u32; 3];
        for axis in 0..3 {
            let low = self.origin[axis].saturating_sub(radius[axis]);
            let high = self.far()[axis]
                .saturating_add(radius[axis])
                .min(limit[axis] - 1);
            origin[axis] = low;
            dims[axis] = high - low + 1;
        }
        Self { origin, dims }
    }

    fn union(self, other: Self) -> Self {
        let mut origin = [0u32; 3];
        let mut dims = [0u32; 3];
        for axis in 0..3 {
            let low = self.origin[axis].min(other.origin[axis]);
            let high = self.far()[axis].max(other.far()[axis]);
            origin[axis] = low;
            dims[axis] = high - low + 1;
        }
        Self { origin, dims }
    }

    fn cover(self, other: Self) -> Self {
        self.union(other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ViewPlan {
    pub(crate) p: Option<Box3>,
    pub(crate) q: Option<Box3>,
    pub(crate) r: Option<Box3>,
}

#[derive(Clone, Debug)]
pub(crate) struct TilePlan {
    pub(crate) core: Box3,
    pub(crate) estimate: Box3,
    pub(crate) views: Vec<ViewPlan>,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub(crate) tiles: Vec<TilePlan>,
    pub(crate) core_dims: [u32; 3],
    pub(crate) estimate_dims: [u32; 3],
    pub(crate) view_p: Vec<[u32; 3]>,
    pub(crate) view_q: Vec<[u32; 3]>,
    pub(crate) view_r: Vec<[u32; 3]>,
    pub(crate) bytes: u64,
}

fn widen(dims: [u32; 3], values: [u32; 3]) -> [u32; 3] {
    [0, 1, 2].map(|axis| dims[axis].max(values[axis]))
}

fn gather_box(range: ([f64; 3], [f64; 3]), dims: [u32; 3]) -> Option<Box3> {
    let (low, high) = range;
    let mut origin = [0u32; 3];
    let mut dims_out = [0u32; 3];
    for axis in 0..3 {
        let limit = f64::from(dims[axis] - 1);
        let margin = MARGIN + 2.0e-6 * low[axis].abs().max(high[axis].abs()).max(1.0);
        if high[axis] < -margin || low[axis] > limit + margin {
            return None;
        }
        let a = (low[axis] - margin).max(0.0);
        let b = (high[axis] + margin).min(limit);
        if a > b {
            return None;
        }
        let room = dims[axis].saturating_sub(2) as f64;
        let first = a.floor().clamp(0.0, room) as u32;
        let last = (b.floor().clamp(0.0, room) as u32 + 1).min(dims[axis] - 1);
        origin[axis] = first;
        dims_out[axis] = last - first + 1;
    }
    Some(Box3 {
        origin,
        dims: dims_out,
    })
}

fn forward_range(view: &JointView<'_>, shared: &JointGrid, indices: Box3) -> ([f64; 3], [f64; 3]) {
    let origin = [
        f64::from(shared.origin[0]),
        f64::from(shared.origin[1]),
        f64::from(shared.origin[2]),
    ];
    let shared_step = [
        f64::from(shared.spacing[0]),
        f64::from(shared.spacing[1]),
        f64::from(shared.spacing[2]),
    ];
    let view_step = [
        f64::from(view.spacing[0]),
        f64::from(view.spacing[1]),
        f64::from(view.spacing[2]),
    ];
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let base = indices.origin;
    let top = indices.far();
    for corner in 0..8usize {
        let index = [0, 1, 2].map(|axis| {
            if (corner >> axis) & 1 == 1 {
                f64::from(top[axis])
            } else {
                f64::from(base[axis])
            }
        });
        let world = [0, 1, 2].map(|axis| origin[axis] + (index[axis] + 0.5) * shared_step[axis]);
        for row in 0..3 {
            let placed = (0..3)
                .map(|column| f64::from(view.forward[row][column]) * world[column])
                .sum::<f64>()
                + f64::from(view.forward_offset[row]);
            let point = placed / view_step[row] - 0.5;
            low[row] = low[row].min(point);
            high[row] = high[row].max(point);
        }
    }
    (low, high)
}

fn inverse_range(view: &JointView<'_>, shared: &JointGrid, indices: Box3) -> ([f64; 3], [f64; 3]) {
    let origin = [
        f64::from(shared.origin[0]),
        f64::from(shared.origin[1]),
        f64::from(shared.origin[2]),
    ];
    let shared_step = [
        f64::from(shared.spacing[0]),
        f64::from(shared.spacing[1]),
        f64::from(shared.spacing[2]),
    ];
    let view_step = [
        f64::from(view.spacing[0]),
        f64::from(view.spacing[1]),
        f64::from(view.spacing[2]),
    ];
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    let base = indices.origin;
    let top = indices.far();
    for corner in 0..8usize {
        let index = [0, 1, 2].map(|axis| {
            if (corner >> axis) & 1 == 1 {
                f64::from(top[axis])
            } else {
                f64::from(base[axis])
            }
        });
        let view_world = [0, 1, 2].map(|axis| (index[axis] + 0.5) * view_step[axis]);
        for row in 0..3 {
            let placed = (0..3)
                .map(|column| f64::from(view.inverse[row][column]) * view_world[column])
                .sum::<f64>()
                + f64::from(view.inverse_offset[row]);
            let point = (placed - origin[row]) / shared_step[row] - 0.5;
            low[row] = low[row].min(point);
            high[row] = high[row].max(point);
        }
    }
    (low, high)
}

pub(crate) fn plan(shared: &JointGrid, views: &[JointView<'_>], edge: u32) -> Plan {
    assert!(edge > 0, "a streaming tile spans at least one voxel");
    let step = edge;
    let count = [0, 1, 2].map(|axis| shared.dims[axis].div_ceil(step));
    let mut tiles = Vec::with_capacity((count[0] * count[1] * count[2]) as usize);
    let mut core_dims = [1u32; 3];
    let mut estimate_dims = [1u32; 3];
    let mut view_p = vec![[0u32; 3]; views.len()];
    let mut view_q = vec![[0u32; 3]; views.len()];
    let mut view_r = vec![[0u32; 3]; views.len()];
    let limits = shared.dims;
    for z in 0..count[2] {
        for y in 0..count[1] {
            for x in 0..count[0] {
                let origin = [x * step, y * step, z * step];
                let dims = [0, 1, 2].map(|axis| (limits[axis] - origin[axis]).min(step));
                let core = Box3 { origin, dims };
                core_dims = widen(core_dims, core.dims);
                let mut estimate = core;
                let mut planned = Vec::with_capacity(views.len());
                for (index, view) in views.iter().enumerate() {
                    let range = forward_range(view, shared, core);
                    let p = gather_box(range, view.dims);
                    let Some(p) = p else {
                        planned.push(ViewPlan {
                            p: None,
                            q: None,
                            r: None,
                        });
                        continue;
                    };
                    let radius = [0, 1, 2].map(|axis| view.kernel_dims[axis] / 2);
                    let q = p.expand(radius, view.dims);
                    let r = q.expand(radius, view.dims);
                    let shared_range = inverse_range(view, shared, r);
                    if let Some(region) = gather_box(shared_range, shared.dims) {
                        estimate = estimate.cover(region);
                    }
                    view_p[index] = widen(view_p[index], p.dims);
                    view_q[index] = widen(view_q[index], q.dims);
                    view_r[index] = widen(view_r[index], r.dims);
                    planned.push(ViewPlan {
                        p: Some(p),
                        q: Some(q),
                        r: Some(r),
                    });
                }
                estimate_dims = widen(estimate_dims, estimate.dims);
                tiles.push(TilePlan {
                    core,
                    estimate,
                    views: planned,
                });
            }
        }
    }
    let core_voxels = voxels(core_dims);
    let estimate_voxels = voxels(estimate_dims);
    let mut total = core_voxels * 4 * 4 + estimate_voxels * 4;
    let buffer_dims = |dims: [u32; 3]| if dims == [0; 3] { [1, 1, 1] } else { dims };
    for (index, view) in views.iter().enumerate() {
        let p = voxels(buffer_dims(view_p[index]));
        let q = voxels(buffer_dims(view_q[index]));
        let r = voxels(buffer_dims(view_r[index]));
        total += p * 4 + q * 4 * 2 + r * 4;
        total += PARAMS_BYTES;
        total += (view.kernel.len() as u64 * 4).max(16);
    }
    Plan {
        tiles,
        core_dims,
        estimate_dims,
        view_p,
        view_q,
        view_r,
        bytes: total,
    }
}

pub(crate) fn choose(
    shared: &JointGrid,
    views: &[JointView<'_>],
    allowance: u64,
) -> Result<Plan, String> {
    let cap = shared.dims.into_iter().max().unwrap_or(1).max(1);
    let mut tried = 0u32;
    for candidate in CANDIDATES {
        let edge = candidate.min(cap);
        if edge == tried {
            continue;
        }
        tried = edge;
        let planned = plan(shared, views, edge);
        if planned.bytes <= allowance {
            return Ok(planned);
        }
    }
    let smallest = plan(shared, views, CANDIDATES[CANDIDATES.len() - 1].min(cap));
    Err(format!(
        "the tiled multi-view deconvolution needs {:.1} MiB of graphics memory, above the {:.1} MiB the graphics allowance leaves free",
        smallest.bytes as f64 / (1u64 << 20) as f64,
        allowance as f64 / (1u64 << 20) as f64,
    ))
}

fn voxels(dims: [u32; 3]) -> u64 {
    u64::from(dims[0]) * u64::from(dims[1]) * u64::from(dims[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(dims: [u32; 3]) -> Vec<f32> {
        vec![0.0; voxels(dims) as usize]
    }

    struct Unused;
    impl crate::JointSource for Unused {
        fn read(&self, _: [u32; 3], _: [u32; 3]) -> Result<Vec<f32>, String> {
            Err("planning reads no voxels".to_string())
        }
    }

    #[test]
    fn the_tile_workspace_does_not_grow_with_the_volume() {
        let identity_matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let kernel = [0.0f32; 125];
        let source = Unused;
        let view = JointView::new(
            [128, 128, 128],
            [1.0, 1.0, 1.0],
            crate::JointPixels::Source(&source),
            [5, 5, 5],
            &kernel,
            identity_matrix,
            [0.0; 3],
            identity_matrix,
            [0.0; 3],
        );
        let small = plan(
            &JointGrid::new([64; 3], [1.0; 3], [0.0; 3]),
            std::slice::from_ref(&view),
            32,
        );
        let large = plan(
            &JointGrid::new([512, 512, 512], [1.0; 3], [0.0; 3]),
            std::slice::from_ref(&view),
            32,
        );
        let larger = plan(
            &JointGrid::new([1024, 1024, 1024], [1.0; 3], [0.0; 3]),
            std::slice::from_ref(&view),
            32,
        );
        assert_eq!(
            large.bytes, larger.bytes,
            "the graphics workspace caps out instead of following the volume"
        );
        assert!(
            large.bytes > small.bytes && large.bytes < 8 << 20,
            "one streaming tile stays under eight MiB: {}",
            large.bytes
        );
        assert!(large.tiles.len() > small.tiles.len());
        let shared = JointGrid::new([256, 256, 64], [1.0; 3], [0.0; 3]);
        let chosen =
            choose(&shared, std::slice::from_ref(&view), large.bytes).expect("a tile fits");
        assert!(chosen.bytes <= large.bytes);
        assert!(chosen.tiles.len() > 1, "a tight budget keeps tiling");
        let error = choose(&shared, std::slice::from_ref(&view), 64)
            .expect_err("no tile fits a tiny allowance");
        assert!(error.contains("graphics allowance"), "{error}");
    }

    #[test]
    fn the_halo_covers_the_kernel_and_rotation() {
        let angle = 0.5f32;
        let forward = [
            [angle.cos(), -angle.sin(), 0.0],
            [angle.sin(), angle.cos(), 0.0],
            [0.0, 0.0, 1.0],
        ];
        let inverse = [
            [angle.cos(), angle.sin(), 0.0],
            [-angle.sin(), angle.cos(), 0.0],
            [0.0, 0.0, 1.0],
        ];
        let measured_values = measured([20, 20, 20]);
        let kernel = [0.03f32; 125];
        let offset = [4.0f32, 3.0, 0.0];
        let inverse_offset = [
            -(angle.cos() * offset[0] + angle.sin() * offset[1]),
            -(-angle.sin() * offset[0] + angle.cos() * offset[1]),
            0.0,
        ];
        let view = JointView::new(
            [20, 20, 20],
            [1.0, 1.0, 1.0],
            measured_values.as_slice(),
            [5, 5, 5],
            &kernel,
            forward,
            offset,
            inverse,
            inverse_offset,
        );
        let shared = JointGrid::new([18, 17, 16], [1.0; 3], [0.0; 3]);
        let planned = plan(&shared, std::slice::from_ref(&view), 6);
        assert!(planned.tiles.len() > 4);
        let mut active = 0;
        for tile in &planned.tiles {
            assert!(tile.estimate.origin[0] <= tile.core.origin[0]);
            let view_plan = tile.views[0];
            let Some(p) = view_plan.p else {
                continue;
            };
            active += 1;
            let q = view_plan.q.unwrap();
            let r = view_plan.r.unwrap();
            assert!(p.dims[0] > 0);
            assert!(q.origin[0] <= p.origin[0]);
            assert!(r.origin[0] <= q.origin[0]);
        }
        assert!(active > 0, "some tiles fall inside the rotated view");
    }
}
