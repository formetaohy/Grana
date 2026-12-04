use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use grana_volume::{Clip, Region};

use crate::brick::BrickTable;
use crate::shadow::ShadowSpace;
use crate::window::{LEVEL_LIMIT, Window};
use grana_display::{Camera, Shading};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct LevelField {
    pub scale: [f32; 4],
    pub shift: [f32; 4],
    pub grid: [u32; 4],
    pub dims: [f32; 4],
    pub span: [u32; 4],
}

impl LevelField {
    const EMPTY: Self = Self {
        scale: [1.0; 4],
        shift: [0.0; 4],
        grid: [0; 4],
        dims: [0.0; 4],
        span: [0; 4],
    };
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct FrameData {
    pub view_projection: [[f32; 4]; 4],
    pub inv_view_projection: [[f32; 4]; 4],
    pub eye: [f32; 4],
    pub light: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub forward: [f32; 4],
    pub region_center: [f32; 4],
    pub region_axis: [[f32; 4]; 3],
    pub atlas: [u32; 4],
    pub shading: [f32; 4],
    pub march: [f32; 4],
    pub viewport: [f32; 4],
    pub jitter: [f32; 4],
    pub planes: [[f32; 4]; 6],
    pub light_view: [[f32; 4]; 4],
    pub light_inverse: [[f32; 4]; 4],
    pub light_reach: [f32; 4],
    pub oit: [u32; 4],
    pub clip: [f32; 4],
    pub tag: [u32; 4],
    pub dims: [f32; 4],
    pub origin: [f32; 4],
    pub axes: [[f32; 4]; 3],
    pub inverses: [[f32; 4]; 3],
    pub projection: [f32; 4],
    pub lens: [f32; 4],
    pub sampling: [f32; 4],
    pub slice: [f32; 4],
    pub slice_view: [f32; 4],
    pub occupancy: [f32; 4],
    pub bounds: [u32; 4],
    pub packs: [u32; 4],
    pub levels: [LevelField; LEVEL_LIMIT],
    pub window: [u32; 4],
    pub solid: [f32; 4],
    pub slab: [f32; 4],
    pub peak: [u32; 4],
    pub sweep: [f32; 4],
    pub sweep_jitter: [[f32; 4]; SWEEP_LIMIT],
    pub sweep_lens: [[f32; 4]; SWEEP_LIMIT],
}

pub(crate) const SWEEP_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CullKey {
    planes: [[u32; 4]; 6],
    region: [u32; 4],
    axis: [[u32; 4]; 3],
    shadow: bool,
    epoch: u64,
}

impl CullKey {
    pub(crate) fn of(data: &FrameData, epoch: u64) -> Self {
        Self {
            planes: std::array::from_fn(|plane| data.planes[plane].map(f32::to_bits)),
            region: data.region_center.map(f32::to_bits),
            axis: std::array::from_fn(|axis| data.region_axis[axis].map(f32::to_bits)),
            shadow: data.march[1] > 0.0,
            epoch,
        }
    }
}

const _: () = {
    assert!(size_of::<FrameData>() == 2640);
    assert!(std::mem::offset_of!(FrameData, region_axis) == 224);
    assert!(std::mem::offset_of!(FrameData, planes) == 352);
    assert!(std::mem::offset_of!(FrameData, light_view) == 448);
    assert!(std::mem::offset_of!(FrameData, dims) == 640);
    assert!(std::mem::offset_of!(FrameData, origin) == 656);
    assert!(std::mem::offset_of!(FrameData, axes) == 672);
    assert!(std::mem::offset_of!(FrameData, inverses) == 720);
    assert!(std::mem::offset_of!(FrameData, projection) == 768);
    assert!(std::mem::offset_of!(FrameData, lens) == 784);
    assert!(std::mem::offset_of!(FrameData, sampling) == 800);
    assert!(std::mem::offset_of!(FrameData, slice) == 816);
    assert!(std::mem::offset_of!(FrameData, slice_view) == 832);
    assert!(std::mem::offset_of!(FrameData, occupancy) == 848);
    assert!(std::mem::offset_of!(FrameData, bounds) == 864);
    assert!(std::mem::offset_of!(FrameData, packs) == 880);
    assert!(std::mem::offset_of!(FrameData, levels) == 896);
    assert!(std::mem::offset_of!(FrameData, window) == 1536);
    assert!(std::mem::offset_of!(FrameData, solid) == 1552);
    assert!(std::mem::offset_of!(FrameData, slab) == 1568);
    assert!(std::mem::offset_of!(FrameData, peak) == 1584);
    assert!(std::mem::offset_of!(FrameData, sweep) == 1600);
    assert!(std::mem::offset_of!(FrameData, sweep_jitter) == 1616);
    assert!(std::mem::offset_of!(FrameData, sweep_lens) == 2128);
    assert!(size_of::<LevelField>() == 80);
};

pub(crate) struct Ladder<'a> {
    pub(crate) window: Window,
    pub(crate) bricks: &'a [Option<BrickTable>],
}

impl Ladder<'_> {
    fn table(&self, level: usize) -> &BrickTable {
        self.bricks[level]
            .as_ref()
            .expect("a window level carries a brick table")
    }
}

pub(crate) struct VolumeView<'a> {
    pub camera: &'a Camera,
    pub region: Region,
    pub clip: Clip,
    pub aspect: f32,
    pub height: u32,
    pub time: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct Ray {
    pub(crate) step: f32,
    pub(crate) solid: f32,
    pub(crate) bounds: [u32; 4],
    pub(crate) channels: usize,
}

impl FrameData {
    pub(crate) fn slab(&mut self, slab: Option<crate::slab::Slab>, accumulate: bool) {
        self.slab = match slab {
            Some(slab) => [
                slab.low as f32,
                slab.high as f32,
                f32::from(u8::from(accumulate)),
                slab.axis as f32,
            ],
            None => [-1.0, -1.0, f32::from(u8::from(accumulate)), 0.0],
        };
    }

    pub(crate) fn sweep(&mut self, step: crate::sweep::Step) {
        assert!(
            step.count > 0
                && step.count as usize <= SWEEP_LIMIT
                && step.shift + step.count <= step.total,
            "a sweep draw marches a run of samples the state buffer holds"
        );
        self.sweep = [
            step.shift as f32,
            step.count as f32,
            step.total as f32,
            f32::from(u8::from(step.resumed)),
        ];
    }

    pub(crate) fn sweep_sample(
        &mut self,
        index: usize,
        phase: u32,
        jitter: glam::Vec2,
        lens: [f32; 4],
    ) {
        assert!(
            index < SWEEP_LIMIT,
            "a sweep draw writes the samples it marches"
        );
        self.sweep_jitter[index] = [jitter.x, jitter.y, phase as f32, 0.0];
        self.sweep_lens[index] = lens;
    }

    pub fn new(
        view: VolumeView<'_>,
        ladder: Ladder<'_>,
        shading: Shading,
        ray: Ray,
        space: ShadowSpace,
    ) -> Self {
        assert!(
            ray.step.is_finite() && ray.step > 0.0,
            "a frame marches at a positive step"
        );
        assert!(
            ray.solid.is_finite() && ray.solid > 0.0,
            "a frame tests solids at a positive step"
        );
        assert!(
            ray.bounds[0] > 0 && ray.bounds[1] >= ray.bounds[0],
            "a frame carries a usable ray bound"
        );
        let VolumeView {
            camera,
            region,
            clip,
            aspect,
            height,
            time,
        } = view;
        let window = ladder.window;
        let first = ladder.table(window.target);
        let mut levels = [LevelField::EMPTY; LEVEL_LIMIT];
        let mut span = 0u32;
        for (rank, level) in window.levels().enumerate() {
            let table = ladder.table(level);
            let (scale, shift) = table.relation(first);
            let counts = table.grid.counts();
            let count = table.grid.count() as u32;
            levels[rank] = LevelField {
                scale: [scale.x, scale.y, scale.z, 1.0],
                shift: [shift.x, shift.y, shift.z, 0.0],
                grid: [counts[0], counts[1], counts[2], table.record_base()],
                dims: [table.dims.x, table.dims.y, table.dims.z, 0.0],
                span: [span, count, level as u32, 0],
            };
            span += count;
        }
        let view_projection = camera.view_projection(aspect, 0.5 * first.world.length());
        let (slice, slice_view) = match camera.slice() {
            Some(frame) => {
                let plane = frame.plane(camera.pivot());
                let normal = plane.normal();
                (
                    [normal.x, normal.y, normal.z, plane.offset()],
                    [0.5 * plane.thickness(), 1.0, 0.0, 0.0],
                )
            }
            None => ([0.0; 4], [0.0; 4]),
        };
        let pixel_scale = camera.pixels_per_world(height);
        let orthographic = camera.projection().orthographic();
        let half = camera.half_height();
        let (half_width, half_height) = if orthographic {
            (half * aspect, half)
        } else {
            let tan = (0.5 * camera.fov_y()).tan();
            (tan * aspect, tan)
        };
        let eye = camera.eye();
        let light = shading.light();
        Self {
            view_projection: view_projection.to_cols_array_2d(),
            inv_view_projection: view_projection.inverse().to_cols_array_2d(),
            eye: [eye.x, eye.y, eye.z, 0.0],
            light: [light.x, light.y, light.z, 0.0],
            right: camera.right().extend(0.0).to_array(),
            up: camera.up().extend(0.0).to_array(),
            forward: camera.forward().extend(0.0).to_array(),
            region_center: [
                region.center().x,
                region.center().y,
                region.center().z,
                if region.enabled() { 1.0 } else { 0.0 },
            ],
            region_axis: std::array::from_fn(|index| {
                let axis = region.axis(index);
                [axis.x, axis.y, axis.z, region.half()[index]]
            }),
            atlas: [first.atlas[0], first.atlas[1], first.atlas[2], 0],
            shading: [shading.ambient, shading.diffuse, 0.0, 0.0],
            march: [ray.step, shading.shadows, ray.channels as f32, 0.0],
            viewport: [0.0; 4],
            jitter: [0.0; 4],
            planes: planes(view_projection),
            light_view: space.view().to_cols_array_2d(),
            light_inverse: space.inverse().to_cols_array_2d(),
            light_reach: space.reach(),
            oit: [0; 4],
            clip: {
                let (normal, offset) = clip.parts();
                [normal[0], normal[1], normal[2], offset]
            },
            tag: [time, 0, 0, 0],
            dims: [first.dims.x, first.dims.y, first.dims.z, 0.0],
            origin: [first.origin.x, first.origin.y, first.origin.z, 0.0],
            axes: std::array::from_fn(|axis| first.axes[axis].extend(0.0).to_array()),
            inverses: std::array::from_fn(|axis| first.inverses[axis].extend(0.0).to_array()),
            levels,
            window: [window.count() as u32, span, 0, 0],
            solid: [ray.solid, 0.0, 0.0, 0.0],
            slab: [-1.0, -1.0, 0.0, 0.0],
            peak: [0; 4],
            projection: [
                f32::from(u8::from(orthographic)),
                0.0,
                half_width,
                half_height,
            ],
            lens: [0.0, 0.0, camera.focus(), camera.aperture()],
            sampling: [pixel_scale, pixel_scale, 0.0, 0.0],
            slice,
            slice_view,
            occupancy: [1.0, 0.0, 0.0, 0.0],
            bounds: ray.bounds,
            packs: [0; 4],
            sweep: [0.0; 4],
            sweep_jitter: [[0.0; 4]; SWEEP_LIMIT],
            sweep_lens: [[0.0; 4]; SWEEP_LIMIT],
        }
    }
}

pub(crate) fn lens(camera: &Camera, index: u32, samples: u32, aspect: f32) -> [f32; 4] {
    assert!(aspect > 0.0, "a view has a positive aspect");
    let focus = camera.focus();
    if !camera.focused() {
        return [0.0, 0.0, focus, 0.0];
    }
    let offset = camera.lens(index, samples);
    let focal = 1.0 / (0.5 * camera.fov_y()).tan();
    [
        offset.x * focal / aspect,
        offset.y * focal,
        focus,
        camera.aperture(),
    ]
}

pub(super) fn reach(camera: &Camera, table: &BrickTable) -> f32 {
    let eye = camera.eye();
    let mut far = (camera.pivot() - eye).length();
    let (low, high) = table.bounds;
    for corner in 0..8 {
        let point = Vec3::new(
            if corner & 1 == 0 { low.x } else { high.x },
            if corner & 2 == 0 { low.y } else { high.y },
            if corner & 4 == 0 { low.z } else { high.z },
        );
        far = far.max((point - eye).length());
    }
    let far = far.max(1.0e-3);
    assert!(
        far > 0.0 && far.is_finite(),
        "a frame names a positive depth reach"
    );
    far * REACH_MARGIN
}

pub(super) const REACH_MARGIN: f32 = 1.25;

pub(super) const SAMPLE_CEILING: u32 = 8192;

const SOLID_FRACTION: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Solid {
    Isosurface,
    Categorical,
}

impl Solid {
    fn fraction(self) -> f32 {
        match self {
            Self::Isosurface => SOLID_FRACTION,
            Self::Categorical => 1.0,
        }
    }
}

pub(super) struct March {
    pub(super) step: f32,
    pub(super) solid: f32,
    pub(super) bounds: [u32; 4],
}

fn voxel_length(camera: &Camera, table: &BrickTable) -> f32 {
    let direction = camera.forward();
    let mut voxel = f32::INFINITY;
    for axis in 0..3 {
        let reach = direction[axis].abs();
        if reach > 1.0e-6 {
            voxel = voxel.min(table.voxel[axis] / reach);
        }
    }
    if voxel.is_finite() {
        voxel
    } else {
        table.voxel.min_element()
    }
}

pub(super) fn march(
    camera: &Camera,
    table: &BrickTable,
    step_scale: f32,
    height: u32,
    solid: Option<Solid>,
) -> March {
    let voxel = voxel_length(camera, table);
    let step = (voxel * step_scale.max(1.0e-3)).max(1.0e-7);
    let solid_step = solid.map_or(step, |solid| {
        (table.voxel.min_element() * solid.fraction()).max(1.0e-7)
    });
    let chord = table.world.length();
    let focal = camera.pixels_per_world(height).max(1.0e-6);
    let nearest = if camera.projection().orthographic() {
        0.0
    } else {
        let centre = 0.5 * (table.bounds.0 + table.bounds.1);
        let half = 0.5 * (table.bounds.1 - table.bounds.0);
        ((camera.eye() - centre).abs() - half)
            .max(Vec3::ZERO)
            .length()
    };
    let pixel = 0.5 * step_scale.max(1.0e-3) * nearest / focal;
    let minimum = match solid {
        Some(_) => solid_step,
        None => step.max(pixel),
    };
    let needed = (chord / minimum).ceil() as u32 + 2;
    let samples = needed.min(SAMPLE_CEILING);
    March {
        step,
        solid: solid_step,
        bounds: [
            samples,
            samples.saturating_mul(4).saturating_add(8),
            u32::from(needed > SAMPLE_CEILING),
            samples.saturating_mul(2).saturating_add(64),
        ],
    }
}

pub(crate) fn planes(view_projection: Mat4) -> [[f32; 4]; 6] {
    let row0 = view_projection.row(0);
    let row1 = view_projection.row(1);
    let row2 = view_projection.row(2);
    let row3 = view_projection.row(3);
    [
        row3 + row0,
        row3 - row0,
        row3 + row1,
        row3 - row1,
        row2,
        row3 - row2,
    ]
    .map(|plane| {
        let normal = plane.truncate().normalize();
        let bias = plane.w / plane.truncate().length();
        [normal.x, normal.y, normal.z, bias]
    })
}
