use super::*;
use crate::window::Window;
use glam::Mat4;

const QUANTUM_BRICK: f32 = 0.5;

const QUANTUM_FLOOR: f32 = 0.5;

const QUANTUM_CEILING: f32 = 24.0;

#[derive(Clone, Copy)]
pub(super) struct Resolution {
    pub(super) length: f32,
    pub(super) angle: f32,
}

impl Resolution {
    pub(super) fn of(pyramid: &Pyramid, level: usize, camera: &Camera, height: u32) -> Self {
        let level = pyramid.level(level.min(pyramid.level_count() - 1));
        let voxel = level.voxel().into_iter().fold(0.0f32, f32::max);
        let brick = grana_volume::BRICK_SIDE as f32 * voxel;
        let point = camera.world_per_point(height.max(1) as f32, camera.distance());
        let length = (QUANTUM_BRICK * brick).clamp(QUANTUM_FLOOR * point, QUANTUM_CEILING * point);
        let reach = (camera.pivot() - camera.eye()).length().max(length);
        Self {
            length,
            angle: length / reach,
        }
    }

    pub(super) fn position(self, values: [f32; 3]) -> [i32; 3] {
        values.map(|value| quantise(value, self.length))
    }

    pub(super) fn direction(self, values: [f32; 3]) -> [i32; 3] {
        values.map(|value| quantise(value, self.angle))
    }
}

pub(super) fn quantise(value: f32, step: f32) -> i32 {
    assert!(
        step > 0.0 && step.is_finite(),
        "a view quantum is a positive length"
    );
    (value / step)
        .round()
        .clamp(i32::MIN as f32, i32::MAX as f32) as i32
}

#[derive(Clone, Copy, PartialEq)]
struct RegionKey {
    enabled: bool,
    center: [i32; 3],
    half: [i32; 3],
    axes: [[i32; 3]; 3],
}

impl RegionKey {
    fn of(region: Region, quantum: Resolution) -> Self {
        Self {
            enabled: region.enabled(),
            center: quantum.position(region.center().to_array()),
            half: quantum.position(region.half().to_array()),
            axes: [0, 1, 2].map(|axis| quantum.direction(region.axis(axis).to_array())),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Hash)]
pub(super) struct SliceKey {
    axis: usize,
    right: [i32; 3],
    up: [i32; 3],
    step: i32,
}

impl SliceKey {
    pub(super) fn of(slice: grana_display::Slice, quantum: Resolution) -> Self {
        Self {
            axis: slice.axis(),
            right: quantum.direction(slice.right().to_array()),
            up: quantum.direction(slice.up().to_array()),
            step: quantise(slice.step(), quantum.length),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct ViewKey {
    pub(super) epoch: u64,
    pub(super) data: u64,
    pub(super) time: u32,
    pub(super) size: [u32; 2],
    pub(super) window: Window,
    region: RegionKey,
    eye: [i32; 3],
    focus: [i32; 3],
    field_of_view: i32,
    projection: grana_display::CameraProjection,
    slice: Option<SliceKey>,
    tile: Option<grana_display::Tile>,
}

pub(super) struct ViewState<'a> {
    pub(super) camera: &'a Camera,
    pub(super) size: [u32; 2],
    pub(super) region: Region,
    pub(super) window: Window,
    pub(super) quantum: Resolution,
}

impl ViewKey {
    pub(super) fn of(epoch: u64, data: u64, time: u32, view: ViewState<'_>) -> Self {
        let ViewState {
            camera,
            size,
            region,
            window,
            quantum,
        } = view;
        Self {
            epoch,
            data,
            time,
            size,
            window,
            region: RegionKey::of(region, quantum),
            eye: quantum.position(camera.eye().to_array()),
            focus: quantum.position(camera.pivot().to_array()),
            field_of_view: quantise(camera.fov_y(), quantum.angle),
            projection: camera.projection(),
            slice: camera.slice().map(|slice| SliceKey::of(slice, quantum)),
            tile: camera.tile(),
        }
    }
}

pub(super) struct TargetCache {
    targets: HashMap<SlotId, FrameTarget>,
}

impl TargetCache {
    pub(super) fn new() -> Self {
        Self {
            targets: HashMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.targets.clear();
    }

    pub(super) fn restart(&mut self, slot: SlotId) {
        let Some(target) = self.targets.get_mut(&slot) else {
            return;
        };
        target.layers = None;
        target.content = None;
        target.detail = None;
        target.phase = 0;
        target.accumulated = 0;
    }

    pub(super) fn current(&self, slot: SlotId) -> Option<&FrameTarget> {
        self.targets.get(&slot)
    }

    pub(super) fn bytes(&self) -> u64 {
        self.targets.values().map(FrameTarget::bytes).sum()
    }

    pub(super) fn take(
        &mut self,
        slot: SlotId,
        device: &Device,
        layouts: &Layouts,
        present: &Present,
        size: [u32; 2],
        temporal: bool,
    ) -> (FrameTarget, bool) {
        match self.targets.remove(&slot) {
            Some(held) if held.size == size && held.temporal.is_some() == temporal => (held, false),
            stale => {
                drop(stale);
                (
                    FrameTarget::new(device, layouts, present, slot, size, temporal),
                    true,
                )
            }
        }
    }

    pub(super) fn put(&mut self, target: FrameTarget) {
        assert!(
            self.targets.insert(target.slot, target).is_none(),
            "a drawn frame returns the target it took"
        );
    }
}

pub(super) struct FrameTarget {
    pub(super) slot: SlotId,
    pub(super) scene: SceneTarget,
    pub(super) temporal: Option<crate::temporal::History>,
    pub(super) present_group: BindGroup,
    pub(super) fade: Option<FadeTarget>,
    pub(super) oit: Option<Oit>,
    pub(super) objects: Option<BindGroup>,
    pub(super) normal: Option<crate::target::NormalTarget>,
    pub(super) ao: Option<crate::ao::Ao>,
    pub(super) surface: Option<crate::surface::Target>,
    pub(super) volume: Option<crate::target::Volume>,
    pub(super) lane: Option<crate::lane::Lanes>,
    pub(super) wavefront: Option<crate::wavefront::Wavefront>,
    stats: Option<BindGroup>,
    empty_march: Option<wgpu::Buffer>,
    compose: Option<BindGroup>,
    settle: Option<BindGroup>,
    temporal_groups: [Option<BindGroup>; crate::table::SAMPLE_SLOTS],
    pub(super) size: [u32; 2],
    pub(super) layers: Option<u64>,
    pub(super) content: Option<u64>,
    pub(super) march: Option<u64>,
    pub(super) composite: Option<u64>,
    pub(super) shadowing: Option<u64>,
    pub(super) splats: Option<u64>,
    pub(super) detail: Option<u64>,
    pub(super) lens: Option<u64>,
    pub(super) camera: Option<Mat4>,
    pub(super) window: Option<Window>,
    pub(super) accumulated: u32,
    pub(super) phase: u32,
    pub(super) evacuated: bool,
    pub(super) restyle: super::restyle::Restyle,
}

pub(crate) struct FadeTarget {
    texture: Texture,
    group: BindGroup,
    bytes: u64,
}

impl FadeTarget {
    pub(crate) fn bytes_of(size: [u32; 2]) -> u64 {
        crate::target::bytes(crate::target::SCENE_FORMAT, size)
    }

    fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl FrameTarget {
    pub(super) fn new(
        device: &Device,
        layouts: &Layouts,
        present: &Present,
        slot: SlotId,
        size: [u32; 2],
        temporal: bool,
    ) -> Self {
        let scene = SceneTarget::new(device, &layouts.depth, size);
        let temporal = match temporal {
            true => Some(crate::temporal::History::new(device, size)),
            false => None,
        };
        let resolved = temporal
            .as_ref()
            .map_or_else(|| scene.color(), crate::temporal::History::resolved);
        let present_group = present.bind(device, resolved, resolved);
        Self {
            slot,
            scene,
            temporal,
            present_group,
            fade: None,
            oit: None,
            objects: None,
            normal: None,
            ao: None,
            surface: None,
            volume: None,
            lane: None,
            wavefront: None,
            stats: None,
            empty_march: None,
            compose: None,
            settle: None,
            temporal_groups: std::array::from_fn(|_| None),
            size,
            layers: None,
            content: None,
            march: None,
            composite: None,
            shadowing: None,
            splats: None,
            detail: None,
            lens: None,
            camera: None,
            window: None,
            accumulated: 0,
            phase: 0,
            evacuated: false,
            restyle: super::restyle::Restyle::default(),
        }
    }

    pub(super) fn evacuate(&mut self) -> u64 {
        if self.evacuated {
            return 0;
        }
        let before = self.bytes();
        let Some(history) = self.temporal.as_mut() else {
            return 0;
        };
        if !history.evacuate() {
            return 0;
        }
        self.wavefront = None;
        self.lane = None;
        self.volume = None;
        self.stats = None;
        self.compose = None;
        self.settle = None;
        self.temporal_groups = std::array::from_fn(|_| None);
        self.evacuated = true;
        let freed = before - self.bytes();
        grana_log::info!(
            target: "grana::render",
            freed = freed,
            "a converged frame releases its accumulation state"
        );
        freed
    }

    pub(super) fn rematerialize(&mut self) {
        self.evacuated = false;
    }

    pub(super) fn objects(&mut self, device: &Device, layouts: &Layouts) -> BindGroup {
        let stale = self.objects.is_none();
        if stale {
            let normal = self
                .normal
                .as_ref()
                .expect("the object surface reads the normal target")
                .view();
            let group = device.create_bind_group(&BindGroupDescriptor {
                label: Some("grana.object.surface.group"),
                layout: &layouts.object_surface,
                entries: &[
                    BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(self.scene.depth()),
                    },
                    BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(normal),
                    },
                ],
            });
            self.objects = Some(group);
        }
        self.objects
            .as_ref()
            .expect("the object surface group is ready")
            .clone()
    }

    pub(super) fn stats(&mut self, device: &Device, layouts: &Layouts) -> BindGroup {
        if self.stats.is_none() {
            let march = match self.lane.as_ref() {
                Some(lanes) => lanes.states().clone(),
                None => self
                    .empty_march
                    .get_or_insert_with(|| {
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("grana.temporal.empty.march"),
                            size: crate::lane::MARCH_STATE_BYTES,
                            usage: wgpu::BufferUsages::STORAGE,
                            mapped_at_creation: false,
                        })
                    })
                    .clone(),
            };
            let history = self
                .temporal
                .as_ref()
                .expect("a temporal frame holds its history");
            self.stats = Some(super::resolve::stats_group(
                device, layouts, history, &march,
            ));
        }
        self.stats
            .as_ref()
            .expect("the temporal stats group is ready")
            .clone()
    }

    pub(super) fn settle(&mut self, device: &Device, layouts: &Layouts) -> BindGroup {
        if self.settle.is_none() {
            let history = self
                .temporal
                .as_ref()
                .expect("a temporal frame holds its history");
            self.settle = Some(super::resolve::settle_group(device, layouts, history));
        }
        self.settle
            .as_ref()
            .expect("the settle group is ready")
            .clone()
    }

    pub(super) fn compose(&mut self, device: &Device, layouts: &Layouts) -> BindGroup {
        if self.compose.is_none() {
            let wavefront = self
                .wavefront
                .as_ref()
                .expect("a composed volume frame holds its wavefront");
            let states = self
                .temporal
                .as_ref()
                .expect("a composed volume frame holds its history")
                .states();
            self.compose = Some(wavefront.compose(device, layouts, states));
        }
        self.compose
            .as_ref()
            .expect("the wavefront compose group is ready")
            .clone()
    }

    pub(super) fn temporal_bind(
        &mut self,
        device: &Device,
        pass: &crate::temporal::Resolve,
        slot: usize,
    ) -> BindGroup {
        let index = slot % crate::table::SAMPLE_SLOTS;
        if self.temporal_groups[index].is_none() {
            let Self {
                temporal,
                scene,
                temporal_groups,
                ..
            } = self;
            let history = temporal
                .as_ref()
                .expect("a temporal frame holds its history");
            temporal_groups[index] = Some(pass.bind(device, slot, scene.color(), history));
        }
        self.temporal_groups[index]
            .as_ref()
            .expect("the temporal group is ready")
            .clone()
    }

    pub(super) fn fade_group(&mut self, device: &Device, present: &Present) -> &BindGroup {
        let Self {
            temporal,
            fade,
            size,
            scene,
            ..
        } = self;
        let size = *size;
        let source = match temporal.as_ref() {
            Some(history) => history.resolved(),
            None => scene.color(),
        };
        let held = fade.get_or_insert_with(|| {
            let texture = crate::target::image(
                device,
                "grana.fade",
                size,
                crate::target::SCENE_FORMAT,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            );
            let view = crate::target::view(&texture);
            let group = present.bind(device, source, &view);
            FadeTarget {
                texture,
                group,
                bytes: crate::target::bytes(crate::target::SCENE_FORMAT, size),
            }
        });
        &held.group
    }

    pub(super) fn drop_fade(&mut self) {
        self.fade = None;
    }

    pub(super) fn bytes(&self) -> u64 {
        let mut total = self.scene.bytes()
            + self
                .temporal
                .as_ref()
                .map_or(0, crate::temporal::History::bytes);
        if let Some(fade) = self.fade.as_ref() {
            total += fade.bytes();
        }
        total
            + self.oit.as_ref().map_or(0, Oit::bytes)
            + self
                .normal
                .as_ref()
                .map_or(0, crate::target::NormalTarget::bytes)
            + self.ao.as_ref().map_or(0, crate::ao::Ao::bytes)
            + self
                .surface
                .as_ref()
                .map_or(0, crate::surface::Target::bytes)
            + self.volume.as_ref().map_or(0, crate::target::Volume::bytes)
            + self.lane.as_ref().map_or(0, crate::lane::Lanes::bytes)
            + self
                .wavefront
                .as_ref()
                .map_or(0, crate::wavefront::Wavefront::bytes)
    }

    pub(super) fn snapshot(&mut self, encoder: &mut CommandEncoder, region: [u32; 4]) {
        let (Some(fade), Some(history)) = (self.fade.as_ref(), self.temporal.as_ref()) else {
            return;
        };
        let extent = Extent3d {
            width: region[2].max(1),
            height: region[3].max(1),
            depth_or_array_layers: 1,
        };
        encoder.copy_texture_to_texture(
            TexelCopyTextureInfo {
                texture: history.resolved_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: region[0],
                    y: region[1],
                    z: 0,
                },
                aspect: TextureAspect::All,
            },
            TexelCopyTextureInfo {
                texture: &fade.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: region[0],
                    y: region[1],
                    z: 0,
                },
                aspect: TextureAspect::All,
            },
            extent,
        );
    }

    pub(super) fn resolved(&self) -> &TextureView {
        match self.temporal.as_ref() {
            Some(history) => history.resolved(),
            None => self.scene.color(),
        }
    }
}
