use bytemuck::{bytes_of, cast_slice};
use glam::Vec3;
use grana_gpu::Pipelines;
use grana_volume::{BrickGrid, Pyramid, Region};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, Buffer, BufferDescriptor, BufferUsages,
    CommandEncoder, ComputePass, ComputePipeline, ComputePipelineDescriptor, Device, Queue,
    ShaderModuleDescriptor, ShaderSource,
};

use crate::brick::{BrickArena, BrickTable};
use crate::frame::ScheduleData;
use crate::layout::Layouts;
use crate::window::Window;
use grana_display::{Camera, CameraProjection};
use grana_volume::BrickRequest;

pub(crate) const BUCKET_COUNT: usize = 128;

const HEADER_WORDS: usize = 4;
const VISIBLE_BASE: usize = HEADER_WORDS;
const BASE_BASE: usize = VISIBLE_BASE + BUCKET_COUNT;
const FILL_BASE: usize = BASE_BASE + BUCKET_COUNT;
const DEMAND_BASE: usize = FILL_BASE + BUCKET_COUNT;
const MISSING: u32 = 0x8000_0000;
pub(crate) const LEVEL_SHIFT: u32 = 28;
const RANK_MASK: u32 = (1 << (u32::BITS - 1 - LEVEL_SHIFT)) - 1;
const CELL_MASK: u32 = (1 << LEVEL_SHIFT) - 1;
const EXCLUDED: u32 = u32::MAX;
const WORKGROUP: u32 = 64;
const CULL_SHADER: &str = concat!(
    include_str!("shader/scene.wgsl"),
    "\n",
    include_str!("shader/brick.wgsl"),
    "\n",
    include_str!("shader/frustum.wgsl"),
    "\n",
    include_str!("shader/schedule.wgsl"),
    "\n",
    include_str!("shader/cull.wgsl")
);
const PLAN_SHADER: &str = concat!(
    include_str!("shader/schedule.wgsl"),
    "\n",
    include_str!("shader/plan.wgsl")
);

pub(crate) fn plan_words(capacity: usize) -> usize {
    DEMAND_BASE + capacity
}

pub(crate) fn plan_bytes(capacity: usize) -> u64 {
    (plan_words(capacity) * size_of::<u32>()) as u64
}

pub(crate) fn bytes(capacity: usize) -> u64 {
    plan_bytes(capacity) + size_of::<ScheduleData>() as u64
}

pub(crate) const READBACK_SLOTS: usize = 4;

pub(crate) fn readback_bytes(capacity: usize) -> u64 {
    READBACK_SLOTS as u64 * plan_bytes(capacity)
}

#[derive(Clone, Copy)]
pub(crate) struct Schedule {
    pub time: u32,
    pub capacity: u32,
    pub dispatch: u32,
    pub bucket_scale: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DemandInfo {
    pub(crate) visible: usize,
    pub(crate) demand: usize,
}

#[derive(Default)]
pub(crate) struct LevelDemand {
    pub(crate) level: usize,
    pub(crate) indices: Vec<u32>,
    pub(crate) missing: Vec<(u32, u32)>,
    pub(crate) requests: Vec<BrickRequest>,
}

#[derive(Default)]
pub(crate) struct Demand {
    pub(crate) counts: DemandInfo,
    pub(crate) levels: Vec<LevelDemand>,
}

impl Demand {
    pub(crate) fn level(&self, level: usize) -> Option<&LevelDemand> {
        self.levels.iter().find(|held| held.level == level)
    }

    pub(crate) fn level_mut(&mut self, level: usize) -> &mut LevelDemand {
        let position = self
            .levels
            .iter()
            .position(|held| held.level == level)
            .expect("a demand holds the level it names");
        &mut self.levels[position]
    }
}

pub(crate) struct Plan {
    capacity: usize,
    buffer: Buffer,
    uniform: Buffer,
    storage_group: BindGroup,
    data_group: BindGroup,
    write_group: Option<BindGroup>,
    dispatch: u32,
}

impl Plan {
    fn new(device: &Device, layouts: &Layouts, label: &'static str, capacity: usize) -> Self {
        let buffer = device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: plan_bytes(capacity),
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform = device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: size_of::<ScheduleData>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let storage_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout: &layouts.plan_storage,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let data_group = device.create_bind_group(&BindGroupDescriptor {
            label: Some(label),
            layout: &layouts.plan_data,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        Self {
            capacity,
            buffer,
            uniform,
            storage_group,
            data_group,
            write_group: None,
            dispatch: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn dispatch(&self) -> u32 {
        self.dispatch
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    fn storage_group(&self) -> &BindGroup {
        &self.storage_group
    }

    fn data_group(&self) -> &BindGroup {
        &self.data_group
    }

    fn write_group(&self) -> &BindGroup {
        self.write_group
            .as_ref()
            .expect("the plan binds the brick arena before it encodes")
    }

    pub fn prepare(&mut self, queue: &Queue, schedule: Schedule) {
        self.dispatch = schedule.dispatch;
        let data = ScheduleData {
            time: schedule.time,
            capacity: schedule.capacity.min(self.capacity as u32),
            bucket_scale: schedule.bucket_scale,
            reserved: 0,
        };
        queue.write_buffer(&self.uniform, 0, bytes_of(&data));
        let header = [0u32; HEADER_WORDS + BUCKET_COUNT];
        queue.write_buffer(&self.buffer, 0, cast_slice(&header));
    }

    pub fn bind_arena(&mut self, device: &Device, layouts: &Layouts, arena: &BrickArena) {
        if self.write_group.is_some() {
            return;
        }
        self.write_group = Some(device.create_bind_group(&BindGroupDescriptor {
            label: Some("grana.arena.write.group"),
            layout: &layouts.level_write,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: arena.buffer().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: self.uniform.as_entire_binding(),
                },
            ],
        }));
    }
}

pub(crate) struct Planner {
    reduce: ComputePipeline,
    volume_count: ComputePipeline,
    volume_scatter: ComputePipeline,
    pub plan: Plan,
}

impl Planner {
    pub fn new(device: &Device, layouts: &Layouts, capacity: usize, pipelines: &Pipelines) -> Self {
        let cull = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.cull"),
            source: ShaderSource::Wgsl(CULL_SHADER.into()),
        });
        let plan = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("grana.plan"),
            source: ShaderSource::Wgsl(PLAN_SHADER.into()),
        });
        let pipeline = |label: &'static str, module: &wgpu::ShaderModule, entry: &str| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&layouts.cull),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: pipelines.cache(),
            })
        };
        let reduce = device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some("grana.plan"),
            layout: Some(&layouts.plan_pipeline),
            module: &plan,
            entry_point: Some("plan_main"),
            compilation_options: Default::default(),
            cache: pipelines.cache(),
        });
        Self {
            reduce,
            volume_count: pipeline("grana.volume.count", &cull, "volume_count"),
            volume_scatter: pipeline("grana.volume.scatter", &cull, "volume_scatter"),
            plan: Plan::new(device, layouts, "grana.plan.buffer", capacity),
        }
    }

    pub fn bind_arena(&mut self, device: &Device, layouts: &Layouts, arena: &BrickArena) {
        self.plan.bind_arena(device, layouts, arena);
    }

    pub fn bytes(&self) -> u64 {
        bytes(self.plan.capacity())
    }

    pub fn encode(&self, encoder: &mut CommandEncoder, scene: &BindGroup) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("grana.plan.count"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, scene, &[]);
            dispatch(&mut pass, &self.volume_count, &self.plan);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("grana.plan.reduce"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.reduce);
            pass.set_bind_group(0, self.plan.data_group(), &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("grana.plan.scatter"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, scene, &[]);
            dispatch(&mut pass, &self.volume_scatter, &self.plan);
        }
    }
}

fn dispatch(pass: &mut ComputePass<'_>, pipeline: &ComputePipeline, plan: &Plan) {
    if plan.dispatch() == 0 {
        return;
    }
    pass.set_pipeline(pipeline);
    pass.set_bind_group(1, plan.write_group(), &[]);
    pass.set_bind_group(2, plan.storage_group(), &[]);
    pass.dispatch_workgroups(plan.dispatch().div_ceil(WORKGROUP), 1, 1);
}

pub(crate) fn decode_plan(
    bytes: &[u8],
    capacity: usize,
    time: u32,
    window: Window,
    pyramid: &Pyramid,
) -> Option<Demand> {
    if bytes.len() < DEMAND_BASE * size_of::<u32>() {
        return None;
    }
    let word = |index: usize| {
        let start = index * size_of::<u32>();
        u32::from_ne_bytes(
            bytes[start..start + size_of::<u32>()]
                .try_into()
                .expect("a plan word holds four bytes"),
        )
    };
    let visible = word(0) as usize;
    let demand = (word(1) as usize)
        .min(capacity)
        .min(bytes.len() / size_of::<u32>() - DEMAND_BASE);
    let mut bucket_of = vec![0u32; demand];
    for bucket in 0..BUCKET_COUNT {
        let base = word(BASE_BASE + bucket);
        let fill = word(FILL_BASE + bucket) as usize;
        if base == EXCLUDED || fill == 0 {
            continue;
        }
        let start = (base as usize).min(demand);
        let end = (start + fill).min(demand);
        for entry in &mut bucket_of[start..end] {
            *entry = bucket as u32;
        }
    }
    let mut grid = Vec::new();
    for level in window.levels() {
        grid.push((level, BrickGrid::new(pyramid.level(level).extent())));
    }
    let mut decoded = Demand {
        counts: DemandInfo { visible, demand },
        levels: Vec::new(),
    };
    for held in window.levels() {
        decoded.levels.push(LevelDemand {
            level: held,
            ..Default::default()
        });
    }
    for (position, bucket) in bucket_of.iter().enumerate() {
        let entry = word(DEMAND_BASE + position);
        let cell = entry & CELL_MASK;
        let rank = (entry >> LEVEL_SHIFT) & RANK_MASK;
        let level = window.target + rank as usize;
        let slot = decoded.level_mut(level);
        slot.indices.push(cell);
        if entry & MISSING == 0 {
            continue;
        }
        let coord = grid
            .iter()
            .find(|(held, _)| *held == level)
            .map(|(_, grid)| grid.coord(cell as usize))
            .expect("a scheduled brick names a level of the window");
        slot.missing.push((cell, *bucket));
        slot.requests.push(BrickRequest::new(time, level, coord));
    }
    Some(decoded)
}

pub(crate) fn bucket_scale(camera: &Camera, origin: [f32; 3], world: [f32; 3]) -> f32 {
    let eye = camera.eye();
    let mut far = 0.0f32;
    for index in 0..8u32 {
        let corner = Vec3::new(
            origin[0] + if index & 1 == 0 { 0.0 } else { world[0] },
            origin[1] + if index & 2 == 0 { 0.0 } else { world[1] },
            origin[2] + if index & 4 == 0 { 0.0 } else { world[2] },
        );
        far = far.max((corner - eye).length());
    }
    BUCKET_COUNT as f32 / far.max(1.0e-6)
}

pub(crate) fn volume_dispatch(window: Window, bricks: &[Option<BrickTable>]) -> u32 {
    window
        .streamed()
        .map(|level| {
            bricks[level]
                .as_ref()
                .map_or(0, |table| table.grid.count() as u32)
        })
        .sum()
}

pub(crate) fn volume_bricks(
    pyramid: &Pyramid,
    camera: &Camera,
    region: Region,
    aspect: f32,
    level: usize,
) -> Vec<u32> {
    assert!(aspect > 0.0, "a view has a positive aspect");
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    frustum.gather(pyramid.level(level))
}

pub(crate) fn volume_count(
    pyramid: &Pyramid,
    camera: &Camera,
    region: Region,
    aspect: f32,
    level: usize,
) -> usize {
    assert!(aspect > 0.0, "a view has a positive aspect");
    let radius = 0.5 * Vec3::from(pyramid.level(0).world_extent()).length();
    let planes = crate::frame::planes(camera.view_projection(aspect, radius));
    let frustum = crate::culling::Frustum::new(planes, region);
    frustum.count(pyramid.level(level))
}

#[derive(Clone, Copy)]
pub(crate) struct TargetView<'a> {
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) camera: &'a Camera,
    pub(crate) height: f32,
    pub(crate) first: usize,
    pub(crate) kept: Option<usize>,
}

const LEVEL_HYSTERESIS: f32 = 1.5;

pub(crate) fn volume_target(view: TargetView<'_>) -> usize {
    let TargetView {
        pyramid,
        camera,
        height,
        first,
        kept,
    } = view;
    let levels = pyramid.level_count();
    let pixel_world = match camera.projection() {
        CameraProjection::Perspective => {
            2.0 * nearest_distance(pyramid.level(0), camera.eye()) * (camera.fov_y() * 0.5).tan()
                / height.max(1.0)
        }
        CameraProjection::Orthographic => 2.0 * camera.half_height() / height.max(1.0),
    };
    let footprint = pixel_world / crate::material::samples_per_voxel(pyramid);
    let wanted = finest_for(pyramid, first, footprint);
    match kept {
        Some(kept)
            if kept >= first
                && kept < levels
                && kept != wanted
                && holds(pyramid, kept, footprint) =>
        {
            kept
        }
        _ => wanted,
    }
}

fn finest_for(pyramid: &Pyramid, first: usize, footprint: f32) -> usize {
    let mut target = first;
    for index in first..pyramid.level_count() {
        if minimum_spacing(pyramid, index) <= footprint {
            target = index;
        } else {
            break;
        }
    }
    target
}

fn holds(pyramid: &Pyramid, level: usize, footprint: f32) -> bool {
    let spacing = minimum_spacing(pyramid, level);
    let finer = spacing / LEVEL_HYSTERESIS;
    let coarser = match level + 1 < pyramid.level_count() {
        true => minimum_spacing(pyramid, level + 1) * LEVEL_HYSTERESIS,
        false => f32::INFINITY,
    };
    footprint >= finer && footprint < coarser
}

fn nearest_distance(level: grana_volume::Level, eye: Vec3) -> f32 {
    let (low, high) = level.bounds();
    let low = Vec3::from(low);
    let high = Vec3::from(high);
    (eye.clamp(low, high) - eye).length()
}

fn minimum_spacing(pyramid: &Pyramid, level: usize) -> f32 {
    let spacing = pyramid.level(level).spacing();
    spacing.x().min(spacing.y()).min(spacing.z())
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_display::Camera;
    use grana_volume::{
        Calibration, ChannelInfo, Extent, Intensity, Level, Spacing, Statistics, VoxelFormat,
        VoxelSemantics,
    };

    fn pyramid() -> Pyramid {
        let fine = Level::new(Extent::new(1024, 1024, 1024), Spacing::new(1.0, 1.0, 1.0));
        let mut levels = vec![fine];
        for _ in 0..2 {
            let coarser = levels.last().expect("a level").coarser();
            levels.push(coarser);
        }
        let statistics = Statistics::declared(Intensity::new(0.0, 255.0), VoxelSemantics::Scalar);
        let channel = ChannelInfo::new("signal", [0.2, 0.6, 0.2], statistics, VoxelFormat::U8);
        Pyramid::new(levels, 3, vec![channel], 1, 1.0, Calibration::Recorded)
    }

    fn target(pyramid: &Pyramid, height: f32) -> usize {
        let mut camera = Camera::new(35.0);
        camera.fit(Vec3::from(pyramid.level(0).world_extent()), 1.0);
        volume_target(TargetView {
            pyramid,
            camera: &camera,
            height,
            first: 0,
            kept: None,
        })
    }

    fn target_kept(pyramid: &Pyramid, height: f32, kept: usize) -> usize {
        let mut camera = Camera::new(35.0);
        camera.fit(Vec3::from(pyramid.level(0).world_extent()), 1.0);
        volume_target(TargetView {
            pyramid,
            camera: &camera,
            height,
            first: 0,
            kept: Some(kept),
        })
    }

    #[test]
    fn a_level_holds_until_the_footprint_leaves_its_band() {
        let sampled = pyramid();
        let mut heights = Vec::new();
        let mut height = 40.0f32;
        while height < 4000.0 {
            heights.push((height, target(&sampled, height)));
            height *= 1.02;
        }
        let mut crossed = 0;
        for pair in heights.windows(2) {
            let [(_, settled), (next_height, wanted)] = pair else {
                continue;
            };
            if settled == wanted {
                continue;
            }
            assert_eq!(
                target_kept(&sampled, *next_height, *settled),
                *settled,
                "a two percent footprint step never flips the level it settled on"
            );
            crossed += 1;
        }
        assert!(
            crossed > 0,
            "the sweep crosses a level boundary the hysteresis has to hold"
        );
        let coarse = target(&sampled, 40.0);
        assert!(coarse > 0, "a small viewport picks a coarser level");
        assert_eq!(
            target_kept(&sampled, 40.0, 0),
            coarse,
            "a footprint far outside the finest band releases it"
        );
    }
}
