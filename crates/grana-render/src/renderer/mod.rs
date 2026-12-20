mod allocate;
mod arrival;
mod draw;
mod plan;
mod render;
pub(crate) mod residency;
mod resolve;
mod resources;
mod signature;
mod timing;
mod view;

use crate::renderer::plan::Residence;
use arrival::{Bounds, Footprint};
use residency::{FrameTarget, TargetCache};
use resources::Resources;
use signature::Signature;
use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::sync::Arc;

use bytemuck::cast_slice;
use glam::Vec3;
use grana_display::Camera;
use grana_gpu::{Pipelines, Poll, Readback};
use grana_volume::{BrickRequest, Clip, Damage, Level, PackedBrick, Pyramid, Region, RequestSet};
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, CommandEncoder, Device, Extent3d, LoadOp,
    Operations, Queue, RenderPassColorAttachment, RenderPassDepthStencilAttachment,
    RenderPassDescriptor, Sampler, SamplerDescriptor, StoreOp, TexelCopyBufferLayout,
    TexelCopyTextureInfo, Texture, TextureAspect, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages, TextureView, TextureViewDescriptor,
};

use crate::atlas::Atlas;
use crate::brick::{BrickArena, BrickTable};
use crate::budget;
use crate::frame::{FrameData, VolumeView};
use crate::layout::Layouts;
use crate::mesh::{MeshPasses, SurfaceInfo};
use crate::oit::Oit;
use crate::oit_resolve::OitResolve;
use crate::overlay::Overlays;
use crate::pick::{self, PICK_ROW, PickId, PickTarget};
use crate::present::Present;
use crate::profile::Profiler;
use crate::reserve;
use crate::schema::SceneFrame;
use crate::section::{SectionPlacement, Sections};
use crate::shadow::{Shadow, ShadowSpace};
use crate::splat::SplatPasses;
use crate::statistics::Statistics;
use crate::target::SceneTarget;
use crate::temporal;
use crate::volume::VolumePass;
use grana_volume::{CHANNEL_LIMIT, PACK};

const DUMMY_VOXEL: [u16; PACK] = [0; PACK];

const INTERACTIVE_SAMPLES: u32 = 64;

const CAPTURE_SAMPLES: u32 = 256;

const PICK_LIFETIME: u64 = 2;

const UNIT: f32 = 65535.0;

#[derive(Default)]
pub(super) struct PickState {
    target: Option<PickTarget>,
    readback: Option<Readback>,
    pending: bool,
    issued: u64,
    ranges: Option<Vec<crate::splat::Range>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewInfo {
    pub level: usize,
    pub visible: usize,
    pub demand: usize,
    pub resident: usize,
    pub(crate) unavailable: usize,
    pub capacity: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub view: ViewInfo,
    pub surfaces: SurfaceInfo,
    pub drawn: bool,
    pub samples: u32,
    pub(crate) presented: Option<u32>,
    pub accumulated: u32,
    pub limit: u32,
    pub history: bool,
    pub rebuilt: bool,
    pub settled: bool,
    pub awaiting: bool,
    pub truncated: bool,
    pub starved: bool,
    pub composed: bool,
    pub submissions: u64,
    pub stamp: u64,
}

impl FrameInfo {
    pub fn complete(self) -> bool {
        self.limit > 0 && self.accumulated >= self.limit
    }

    pub fn stable(self) -> bool {
        self.drawn
            && self.settled
            && !self.awaiting
            && !self.starved
            && self.view.resident >= self.view.demand
            && self.surfaces.complete()
    }

    pub fn presentable(self) -> bool {
        self.stable() && self.complete()
    }
}

#[derive(Clone, Default)]
pub struct Requests {
    pub volume: Vec<BrickRequest>,
    pub prefetch: Vec<BrickRequest>,
    pub wanted: Vec<BrickRequest>,
    pub(crate) unavailable: Vec<BrickRequest>,
}

#[derive(Clone, Copy)]
enum Reset<'a> {
    Dataset,
    Residency(&'a Queue),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Cadence {
    pub(crate) quanta: u64,
    pub(crate) encode: f64,
    pub(crate) submit: f64,
    pub(crate) waited: f64,
    pub(crate) total: f64,
    pub(crate) prepared: f64,
    pub(crate) drained: u64,
}

impl Cadence {
    pub fn quanta(&self) -> u64 {
        self.quanta
    }

    pub fn encode(&self) -> f64 {
        self.encode
    }

    pub fn submit(&self) -> f64 {
        self.submit
    }

    pub fn waited(&self) -> f64 {
        self.waited
    }

    pub fn total(&self) -> f64 {
        self.total
    }

    pub fn prepared(&self) -> f64 {
        self.prepared
    }

    pub fn drained(&self) -> u64 {
        self.drained
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SliceTargets<'a> {
    pub(crate) color: &'a TextureView,
    pub(crate) depth: &'a TextureView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    samples: u32,
    awaits: bool,
    holds: bool,
    prefetch: bool,
}

impl Delivery {
    pub const IMMEDIATE: Self = Self {
        samples: INTERACTIVE_SAMPLES,
        awaits: false,
        holds: false,
        prefetch: true,
    };

    pub fn capped(samples: NonZeroU32) -> Self {
        Self {
            samples: samples.get(),
            awaits: false,
            holds: false,
            prefetch: true,
        }
    }

    pub fn assured(samples: NonZeroU32) -> Self {
        Self {
            samples: samples.get(),
            awaits: true,
            holds: true,
            prefetch: false,
        }
    }

    pub fn captured(samples: Option<NonZeroU32>) -> Self {
        Self {
            samples: samples.map_or(CAPTURE_SAMPLES, NonZeroU32::get),
            awaits: true,
            holds: true,
            prefetch: true,
        }
    }

    pub fn exact(samples: NonZeroU32) -> Self {
        Self {
            samples: samples.get(),
            awaits: false,
            holds: true,
            prefetch: true,
        }
    }

    pub fn awaits(self) -> bool {
        self.awaits
    }

    pub(crate) fn prefetches(self) -> bool {
        self.prefetch
    }

    pub fn holds(self) -> bool {
        self.holds
    }

    pub fn samples(self) -> u32 {
        self.samples
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SlotId(u32);

impl SlotId {
    pub const PRIMARY: Self = Self(0);

    pub fn new(index: u32) -> Self {
        Self(index)
    }

    pub fn index(self) -> u32 {
        self.0
    }
}

pub struct Frame<'a, 'b> {
    pub(crate) slot: SlotId,
    pub(crate) target: &'a TextureView,
    pub(crate) size: [u32; 2],
    pub(crate) camera: &'a Camera,
    pub(crate) viewport: [u32; 4],
    pub(crate) time: u32,
    pub(crate) region: Region,
    pub(crate) clip: Clip,
    pub(crate) exposure: f32,
    pub(crate) scene: &'a SceneFrame<'b>,
    pub(crate) delivery: Delivery,
}

pub struct FrameParts<'a, 'b> {
    pub slot: SlotId,
    pub target: &'a TextureView,
    pub size: [u32; 2],
    pub camera: &'a Camera,
    pub viewport: [u32; 4],
    pub time: u32,
    pub region: Region,
    pub clip: Clip,
    pub exposure: f32,
    pub scene: &'a SceneFrame<'b>,
    pub delivery: Delivery,
}

impl<'a, 'b> Frame<'a, 'b> {
    pub fn new(parts: FrameParts<'a, 'b>) -> Self {
        let FrameParts {
            slot,
            target,
            size,
            camera,
            viewport,
            time,
            region,
            clip,
            exposure,
            scene,
            delivery,
        } = parts;
        Self {
            slot,
            target,
            size,
            camera,
            viewport,
            time,
            region,
            clip,
            exposure,
            scene,
            delivery,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Placement {
    pub(crate) budget: u64,
    pub(crate) detail: crate::Detail,
    pub(crate) frame: budget::FrameBudget,
    pub(crate) surface: u64,
}

impl Placement {
    pub fn new(
        budget: u64,
        detail: crate::Detail,
        frame: budget::FrameBudget,
        surface: u64,
    ) -> Self {
        Self {
            budget,
            detail,
            frame,
            surface,
        }
    }
}

#[derive(Clone, Copy)]
struct FrameNeed {
    size: [u32; 2],
    demand: budget::Demand,
    slice: bool,
}

pub struct Renderer {
    layouts: Layouts,
    present: Present,
    targets: TargetCache,
    resources: Option<Resources>,
    volume: VolumePass,
    surface: crate::surface::Pipeline,
    oit_resolve: OitResolve,
    gtao: crate::ao::AoPipeline,
    meshes: Option<MeshPasses>,
    splats: Option<SplatPasses>,
    dummy: TextureView,
    dummy_label: TextureView,
    dummy_oit: Oit,
    dummy_ao: BindGroup,

    atlas_sampler: Sampler,
    times: HashMap<SlotId, u32>,
    budget: u64,
    residency_target: u64,
    total: u64,
    frames: u64,
    mesh_budget: u64,
    surface_plan: u64,
    demand: budget::Demand,
    residence: Residence,
    layers: u64,
    delivery: Delivery,
    transparent: bool,
    transparency: Option<(u64, bool)>,
    exporting: bool,
    export_level: Option<usize>,
    pin: Option<usize>,
    streaming: bool,
    wanted: usize,
    deficit: usize,
    reclaim: bool,
    degraded: Option<String>,
    temporal: temporal::Resolve,
    current: SlotId,
    declared: HashSet<SlotId>,
    needs: HashMap<SlotId, FrameNeed>,
    sections: Sections,
    sliced: HashMap<SlotId, bool>,
    overlay: Overlays,
    viewports: HashMap<SlotId, [u32; 4]>,
    regions: HashMap<SlotId, [u32; 4]>,
    picks: HashMap<SlotId, PickState>,
    sequence: u64,
    infos: HashMap<SlotId, FrameInfo>,
    waits: u64,
    uploads: u64,
    rewritten: u64,
    churned: u64,
    denied: u64,
    dropped: u64,
    superseded: u64,
    discarded: u64,
    profiler: Option<Profiler>,
    transfer: grana_gpu::Transfer,
    transferred: grana_gpu::Counters,
    cadence: Cadence,
    pipelines: Pipelines,
    pending: VecDeque<wgpu::SubmissionIndex>,
    stamps: HashMap<SlotId, u64>,
    arrivals: Vec<Bounds>,
    arrival_epoch: u64,
    arrival_flood: bool,
    footprint: Footprint,
}

pub(crate) const RUNAHEAD: usize = 2;

impl Renderer {
    pub fn new(
        device: &Device,
        queue: &Queue,
        format: TextureFormat,
        pipelines: &Pipelines,
    ) -> Result<Self, String> {
        let layouts = Layouts::new(device);
        let dummy = dummy_texture(device, queue);
        let dummy_label = dummy_label_texture(device, queue);
        let dummy_oit = Oit::new(device, &layouts, crate::fragment::Fragment::singleton());
        let dummy_ao = crate::ao::dummy(device, queue, &layouts);
        let atlas_sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("grana.atlas.sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let sections = Sections::new(device, &layouts, pipelines);
        let temporal = temporal::Resolve::new(device, &layouts, pipelines);
        let present = Present::new(device, format, pipelines);
        let volume = VolumePass::new(device, &layouts, pipelines);
        let surface = crate::surface::Pipeline::new(device, &layouts, pipelines);
        let overlay = Overlays::new(device, pipelines);
        let renderer = Self {
            present,
            targets: TargetCache::new(),
            resources: None,
            volume,
            surface,
            oit_resolve: OitResolve::new(device, &layouts, pipelines),
            gtao: crate::ao::AoPipeline::new(device, &layouts, pipelines),
            meshes: None,
            splats: None,
            layouts,
            dummy,
            dummy_label,
            dummy_oit,
            dummy_ao,
            atlas_sampler,
            times: HashMap::new(),
            budget: 0,
            residency_target: 0,
            total: budget::DEFAULT_BUDGET,
            frames: 0,
            mesh_budget: 0,
            surface_plan: 0,
            demand: budget::Demand::full(),
            residence: Residence::new(),
            layers: crate::fragment::LAYER_MIN,
            delivery: Delivery::IMMEDIATE,
            transparent: false,
            transparency: None,
            exporting: false,
            export_level: None,
            pin: None,
            streaming: false,
            wanted: 0,
            deficit: 0,
            reclaim: false,
            degraded: None,
            temporal,
            current: SlotId::PRIMARY,
            declared: HashSet::from([SlotId::PRIMARY]),
            needs: HashMap::new(),
            sections,
            sliced: HashMap::new(),
            overlay,
            viewports: HashMap::new(),
            regions: HashMap::new(),
            picks: HashMap::new(),
            sequence: 0,
            infos: HashMap::new(),
            waits: 0,
            uploads: 0,
            rewritten: 0,
            churned: 0,
            denied: 0,
            dropped: 0,
            superseded: 0,
            discarded: 0,
            profiler: Profiler::new(device, queue),
            transfer: grana_gpu::Transfer::new(device),
            transferred: grana_gpu::Counters::default(),
            cadence: Cadence::default(),
            pipelines: pipelines.clone(),
            pending: VecDeque::new(),
            stamps: HashMap::new(),
            arrivals: Vec::new(),
            arrival_epoch: 0,
            arrival_flood: false,
            footprint: Footprint::default(),
        };
        Ok(renderer)
    }

    pub fn declare_slot(&mut self, slot: SlotId) {
        self.declared.insert(slot);
    }

    pub fn drop_slot(&mut self, slot: SlotId) {
        assert!(slot != SlotId::PRIMARY, "the primary slot never drops");
        self.declared.remove(&slot);
        self.needs.remove(&slot);
        if let Some(target) = self.targets.take_out(slot) {
            drop(target);
        }
        self.sliced.remove(&slot);
        self.viewports.remove(&slot);
        self.regions.remove(&slot);
        self.picks.remove(&slot);
        self.infos.remove(&slot);
        self.stamps.remove(&slot);
        self.times.remove(&slot);
        self.residence.drop_slot(slot);
    }

    fn info(&self) -> FrameInfo {
        self.infos.get(&self.current).copied().unwrap_or_default()
    }

    fn info_mut(&mut self) -> &mut FrameInfo {
        self.infos.entry(self.current).or_default()
    }

    pub fn stamp(&self, slot: SlotId) -> u64 {
        self.stamps.get(&slot).copied().unwrap_or(0)
    }
    pub fn format(&self) -> TextureFormat {
        self.present.format()
    }

    pub fn cadence(&self) -> Cadence {
        self.cadence
    }

    pub fn reset_cadence(&mut self) {
        self.cadence = Cadence::default();
    }

    pub fn budget(&self) -> u64 {
        self.budget
    }

    pub fn splat_budget(&self) -> u64 {
        budget::splat_reservation(self.total, self.demand)
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn generation(&self) -> u64 {
        self.residence.generation()
    }

    pub fn wanted(&self) -> usize {
        self.wanted
    }

    pub fn streaming(&self) -> bool {
        self.streaming
    }

    pub fn slots(&self) -> usize {
        self.resources.as_ref().map_or(0, Resources::slots)
    }

    pub fn first_level(&self) -> usize {
        self.resources.as_ref().map_or(0, Resources::first_level)
    }

    fn support_budget(&self, budget: u64) -> Result<u64, String> {
        let support = self.support();
        if budget <= support {
            return Err(format!(
                "a renderer needs {:.1} MiB for its presentation buffers, above the {:.1} MiB texture budget",
                support as f64 / (1u64 << 20) as f64,
                budget as f64 / (1u64 << 20) as f64,
            ));
        }
        Ok(budget - support)
    }

    pub fn capacity(
        &self,
        device: &Device,
        pyramid: &Pyramid,
        placement: Placement,
    ) -> Result<usize, String> {
        let Placement {
            budget,
            detail,
            frame,
            surface,
        } = placement;
        let budget = self.support_budget(budget)?;
        let (_, _, residency) = export_budget(budget, frame, surface)?;
        let plan = reserve::Plan::export(
            pyramid,
            residency,
            detail.bricks() + 1,
            self.labels_capacity(pyramid),
            device.limits().max_texture_dimension_3d,
            device.limits().max_buffer_size,
        )?;
        Ok(plan.slots().capacity())
    }

    pub fn reserve(
        &mut self,
        device: &Device,
        pyramid: &Pyramid,
        placement: Placement,
    ) -> Result<(), String> {
        let Placement {
            budget,
            detail,
            frame,
            surface,
        } = placement;
        let budget = self.support_budget(budget)?;
        let (frames, _, residency) = export_budget(budget, frame, surface)?;
        let requested = detail.bricks() + 1;
        let plan = reserve::Plan::export(
            pyramid,
            residency,
            requested,
            self.labels_capacity(pyramid),
            device.limits().max_texture_dimension_3d,
            device.limits().max_buffer_size,
        )?
        .with_surface(surface);
        let room = plan.slots().capacity();
        let streaming = requested > room;
        let wanted = requested.min(room);
        let plan = if streaming {
            reserve::Plan::export(
                pyramid,
                residency,
                wanted,
                self.labels_capacity(pyramid),
                device.limits().max_texture_dimension_3d,
                device.limits().max_buffer_size,
            )?
            .with_surface(surface)
        } else {
            plan
        };
        let (installed, _) = self.install(device, pyramid, plan, Reset::Dataset)?;
        self.total = budget;
        self.demand = frame.demand;
        self.frames = frames;
        self.layers = crate::fragment::LAYER_MIN;
        self.wanted = if streaming {
            wanted.min(installed)
        } else {
            wanted
        };
        self.streaming = streaming;
        self.deficit = 0;
        self.reclaim = false;
        self.degraded = None;
        self.exporting = false;
        Ok(())
    }

    pub fn release(&mut self) {
        self.resources = None;
        self.meshes = None;
        self.splats = None;
        self.targets.clear();
        self.transfer.discard();
        self.times.clear();
        self.sliced.clear();
        self.viewports.clear();
        self.regions.clear();
        for pick in self.picks.values_mut() {
            pick.readback = None;
            pick.pending = false;
        }
        self.infos.clear();
        self.stamps.clear();
        self.sections.clear();
        self.arrivals.clear();
        self.arrival_flood = false;
        self.budget = 0;
        self.residency_target = 0;
        self.frames = 0;
        self.mesh_budget = 0;
        self.surface_plan = 0;
        self.layers = crate::fragment::LAYER_MIN;
        self.needs.clear();
        self.exporting = false;
        self.export_level = None;
        self.pin = None;
        self.streaming = false;
        self.wanted = 0;
        self.deficit = 0;
        self.reclaim = false;
        self.degraded = None;
    }

    pub fn seed_hollow(&mut self, mask: crate::BrickMask) {
        let masks = mask.into_words();
        if masks.is_empty() {
            return;
        }
        let resources = self
            .resources
            .as_mut()
            .expect("a brick mask belongs to an installed dataset");
        for &(time, level, _) in &masks {
            assert!(time < resources.pyramid.frame_count());
            if let Some(table) = &mut resources.bricks[level] {
                table.invalidate();
            }
        }
        let forgotten = resources.atlas.restore_hollow(masks);
        resources.drop_hollows(&forgotten);
    }

    pub fn hollow_words(&self) -> Vec<(u32, usize, Vec<u64>)> {
        self.resources
            .as_ref()
            .map_or_else(Vec::new, |resources| resources.atlas.hollow_words())
    }

    pub fn hollow_digest(&self) -> u64 {
        self.resources
            .as_ref()
            .map_or(0, |resources| resources.atlas.hollow_digest())
    }

    pub fn hollow_known(&self) -> u64 {
        self.resources
            .as_ref()
            .map_or(0, |resources| resources.atlas.hollow_known())
    }

    pub fn hollow_holds_time(&self, time: u32) -> bool {
        self.resources
            .as_ref()
            .is_some_and(|resources| resources.atlas.hollow_holds_time(time))
    }

    pub fn degraded(&self) -> Option<&str> {
        self.degraded.as_deref()
    }

    fn degrade(&mut self, slot_bytes: u64) {
        if self.degraded.is_some() {
            return;
        }
        let need = self.wanted as u64 * slot_bytes;
        self.degraded = Some(format!(
            "this export shows {} bricks at its full detail and needs {:.1} MiB for them, more than the graphics device leaves for it; lower the export resolution",
            self.wanted,
            need as f64 / (1u64 << 20) as f64
        ));
    }

    fn grow(&mut self, device: &Device, queue: &Queue) {
        let Some((slots, slot_bytes, pyramid)) = self
            .resources
            .as_ref()
            .map(|held| (held.slots(), held.slot_bytes, held.pyramid.clone()))
        else {
            return;
        };
        let wanted = (slots + self.deficit.max(1)).min(self.wanted);
        if wanted <= slots {
            self.degrade(slot_bytes);
            return;
        }
        let residency = self
            .total
            .saturating_sub(self.frames)
            .saturating_sub(self.splat_budget())
            .saturating_sub(self.surface_plan);
        let plan = match reserve::Plan::export(
            &pyramid,
            residency,
            wanted,
            self.labels_capacity(&pyramid),
            device.limits().max_texture_dimension_3d,
            device.limits().max_buffer_size,
        ) {
            Ok(plan) => plan.with_surface(self.surface_plan),
            Err(_) => {
                self.degrade(slot_bytes);
                return;
            }
        };
        match self.install(device, &pyramid, plan, Reset::Residency(queue)) {
            Ok((installed, _)) if installed > slots => {}
            _ => self.degrade(slot_bytes),
        }
    }

    fn install(
        &mut self,
        device: &Device,
        pyramid: &Pyramid,
        mut plan: reserve::Plan,
        reset: Reset,
    ) -> Result<(usize, reserve::Plan), String> {
        let max_dimension = device.limits().max_texture_dimension_3d;
        if let Reset::Residency(queue) = reset
            && self.resources.is_some()
        {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("grana.install.flush"),
            });
            self.transfer.encode(&mut encoder);
            match self.transfer.submit(encoder, queue) {
                Ok((counters, _)) => self.transferred += counters,
                Err(detail) => return Err(detail),
            }
        }
        let carried = self
            .resources
            .as_ref()
            .filter(|resources| {
                matches!(reset, Reset::Residency(_)) && same_layout(&resources.pyramid, pyramid)
            })
            .map(|resources| {
                (
                    resources.atlas.hollow_words(),
                    resources.atlas.unavailable_words(),
                )
            });
        let mut previous = self.resources.take();
        loop {
            match Resources::new(
                device,
                &self.layouts,
                &self.atlas_sampler,
                &self.dummy,
                &self.dummy_label,
                pyramid,
                &plan,
            ) {
                Ok(mut resources) => {
                    let replacing = !(matches!(reset, Reset::Residency(_))
                        && previous
                            .as_ref()
                            .is_some_and(|old| same_layout(&old.pyramid, pyramid)));
                    if let Reset::Residency(queue) = reset
                        && let Some(old) = previous
                            .as_ref()
                            .filter(|resources| same_layout(&resources.pyramid, pyramid))
                    {
                        resources.carry(device, queue, old);
                    }
                    if replacing {
                        self.residence.setup(pyramid);
                    } else {
                        self.residence.reinstall(pyramid);
                    }
                    let installed = resources.slots();
                    self.resources = Some(resources);
                    if let Some((hollow, unavailable)) = carried {
                        let resources = self.resources.as_mut().expect("the dataset is installed");
                        resources.atlas.restore_hollow(hollow);
                        resources.atlas.restore_unavailable(unavailable);
                    }
                    self.budget = plan.budget();
                    self.residency_target = plan.budget();
                    self.mesh_budget = plan.surface();
                    self.surface_plan = plan.surface();
                    if let Some(meshes) = self.meshes.as_mut() {
                        meshes.set_budget(self.mesh_budget);
                    }
                    drop(previous);
                    match reset {
                        Reset::Dataset => {
                            self.transfer.discard();
                            self.targets.clear();
                            self.meshes = None;
                            self.sections.clear();
                        }
                        Reset::Residency(_) => return Ok((installed, plan)),
                    }
                    self.times.clear();
                    self.sliced.clear();
                    self.viewports.clear();
                    self.regions.clear();
                    for pick in self.picks.values_mut() {
                        pick.readback = None;
                        pick.pending = false;
                    }
                    self.infos.clear();
                    self.stamps.clear();
                    return Ok((installed, plan));
                }
                Err(resources::Shortfall::Memory) => {
                    if let Some(old) = previous.take() {
                        drop(old);
                        continue;
                    }
                    let Some(smaller) = plan.shrink(max_dimension) else {
                        let least = reserve::least(
                            pyramid,
                            reserve::slot_bytes(pyramid),
                            self.labels_capacity(pyramid),
                        );
                        return Err(format!(
                            "the graphics device cannot hold the smallest brick residency of {:.1} MiB",
                            least as f64 / (1u64 << 20) as f64
                        ));
                    };
                    grana_log::warn!(
                        target: "grana::render",
                        budget = smaller.budget(),
                        "the graphics device is short of memory, so the brick residency shrinks"
                    );
                    plan = smaller;
                }
                Err(resources::Shortfall::Detail(detail)) => {
                    self.resources = previous;
                    return Err(detail);
                }
            }
        }
    }

    fn fit(&mut self, device: &Device, queue: &Queue, surface: u64) -> Result<(), String> {
        if self.exporting {
            return Ok(());
        }
        let needs = self
            .declared
            .iter()
            .filter_map(|slot| self.needs.get(slot).copied())
            .collect::<Vec<_>>();
        let demand = needs
            .iter()
            .fold(budget::Demand::none(), |held, need| held.union(need.demand));
        let Some(pyramid) = self.resources.as_ref().map(|held| held.pyramid.clone()) else {
            self.demand = demand;
            return Ok(());
        };
        let enabled = demand.volume && !self.demand.volume;
        let total = self.total;
        if total == 0 {
            return Err("the renderer has no texture budget".to_string());
        }
        let labels = self.labels_capacity(&pyramid);
        let least = reserve::least(&pyramid, reserve::slot_bytes(&pyramid), labels);
        let (frames, layers, residency) = split_budget(total, &needs, surface, least)?;
        let splats = budget::splat_reservation(total, demand);
        let install = residency != self.residency_target
            || enabled
            || self.residency_target == 0
            || self.surface_outdated(surface);
        if install {
            let plan = reserve::Plan::display(
                &pyramid,
                residency,
                if demand.volume { self.wanted } else { 0 },
                labels,
                device.limits().max_texture_dimension_3d,
                device.limits().max_buffer_size,
            )?
            .with_surface(surface);
            let (_, actual) = self.install(device, &pyramid, plan, Reset::Residency(queue))?;
            if actual.budget() < residency {
                self.total = frames
                    .saturating_add(splats)
                    .saturating_add(surface)
                    .saturating_add(actual.budget());
            }
        }
        self.demand = demand;
        self.frames = frames;
        self.layers = layers;
        Ok(())
    }

    fn support(&self) -> u64 {
        self.present.bytes() + self.overlay.bytes() + self.sections.bytes()
    }

    fn labels_capacity(&self, pyramid: &Pyramid) -> usize {
        crate::label::label_capacity(pyramid)
    }

    pub fn set_transparent(&mut self, transparent: bool) {
        if self.transparent != transparent {
            self.transparent = transparent;
        }
    }

    pub fn holds(&self, pyramid: &Pyramid) -> bool {
        self.resources
            .as_ref()
            .is_some_and(|held| same_layout(&held.pyramid, pyramid))
    }

    pub fn invalidate(&mut self, pyramid: &Pyramid) {
        assert!(
            self.holds(pyramid),
            "an invalidated dataset keeps the resident layout"
        );
        let resources = self
            .resources
            .as_mut()
            .expect("an invalidated dataset is resident");
        resources.pyramid = pyramid.clone();
        resources.invalidate();
        self.release_mask();
        self.transfer.discard();
        self.residence.invalidate();
        self.restart_all();
    }

    fn restart_all(&mut self) {
        self.targets.restart_all();
        self.infos.clear();
        self.stamps.clear();
    }

    pub fn begin_export(&mut self, samples: u32) {
        assert!(samples > 0, "an export draws at least one sample");
        self.targets.clear();
        self.residence.begin_export();
        self.restart_all();
        self.exporting = true;
    }

    pub fn restart(&mut self) {
        self.restart_all();
    }

    pub fn set_export_floor(&mut self, floor: usize) {
        assert!(
            self.exporting,
            "an export names the truncation floor it draws while it is exporting"
        );
        self.export_level = Some(floor);
    }

    pub fn set_level_pin(&mut self, pin: Option<usize>) {
        self.pin = pin;
    }

    pub fn set_dataset(
        &mut self,
        device: &Device,
        pyramid: &Pyramid,
        budget: u64,
        frame: budget::FrameBudget,
        mask: crate::BrickMask,
    ) -> Result<(), String> {
        if budget == 0 {
            return Err("a renderer needs a positive texture budget".to_string());
        }
        let budget = self.support_budget(budget)?;
        let wanted = mask.capacity(pyramid);
        let labels = self.labels_capacity(pyramid);
        let least = reserve::least(pyramid, reserve::slot_bytes(pyramid), labels);
        let need = FrameNeed {
            size: frame.size,
            demand: frame.demand,
            slice: false,
        };
        let (frames, layers, residency) = split_budget(budget, &[need], 0, least)?;
        let plan = reserve::Plan::display(
            pyramid,
            residency,
            if frame.demand.volume { wanted } else { 0 },
            labels,
            device.limits().max_texture_dimension_3d,
            device.limits().max_buffer_size,
        )?;
        let (_, actual) = self.install(device, pyramid, plan, Reset::Dataset)?;
        self.total = if actual.budget() < residency {
            frames
                .saturating_add(budget::splat_reservation(budget, frame.demand))
                .saturating_add(actual.budget())
        } else {
            budget
        };
        self.declared.clear();
        self.declared.insert(SlotId::PRIMARY);
        self.needs.clear();
        self.needs.insert(SlotId::PRIMARY, need);
        self.demand = frame.demand;
        self.frames = frames;
        self.layers = layers;
        self.wanted = wanted;
        self.deficit = 0;
        self.reclaim = false;
        self.exporting = false;
        self.streaming = false;
        self.degraded = None;
        self.seed_hollow(mask);
        Ok(())
    }

    fn surface_outdated(&self, surface: u64) -> bool {
        surface > self.surface_plan || self.surface_plan > surface.saturating_mul(4).max(1)
    }

    fn replan_surface(
        &mut self,
        device: &Device,
        queue: &Queue,
        surface: u64,
    ) -> Result<(), String> {
        if !self.surface_outdated(surface) {
            return Ok(());
        }
        let Some(pyramid) = self.resources.as_ref().map(|held| held.pyramid.clone()) else {
            return Ok(());
        };
        let residency = self
            .total
            .saturating_sub(self.frames)
            .saturating_sub(self.splat_budget())
            .saturating_sub(surface);
        let plan = reserve::Plan::export(
            &pyramid,
            residency,
            self.wanted.max(1),
            self.labels_capacity(&pyramid),
            device.limits().max_texture_dimension_3d,
            device.limits().max_buffer_size,
        )?
        .with_surface(surface);
        let (installed, _) = self.install(device, &pyramid, plan, Reset::Residency(queue))?;
        self.streaming = self.wanted > installed;
        Ok(())
    }

    pub fn draw(
        &mut self,
        device: &Device,
        queue: &Queue,
        frame: Frame<'_, '_>,
    ) -> Result<FrameInfo, String> {
        self.draw_frame(device, queue, frame)
    }

    fn draw_frame(
        &mut self,
        device: &Device,
        queue: &Queue,
        frame: Frame<'_, '_>,
    ) -> Result<FrameInfo, String> {
        if frame.size[0] == 0 || frame.size[1] == 0 {
            return Err("the surface is not empty".to_string());
        }
        if !frame.exposure.is_finite() || frame.exposure <= 0.0 {
            return Err("an exposure scales radiance by a positive factor".to_string());
        }
        if frame.viewport != [0, 0, frame.size[0], frame.size[1]] {
            return Err("a frame renders the full target surface".to_string());
        }
        self.current = frame.slot;
        self.declared.insert(frame.slot);
        let size = frame.size;
        let mut worst_march = None;
        if let Some(profiler) = self.profiler.as_mut() {
            profiler.poll(device)?;
            worst_march = profiler.worst_march();
        }
        self.volume.adapt(worst_march);
        if self.reclaim {
            self.reclaim = false;
            self.grow(device, queue);
        }
        let transparent = self.transparency(&frame);
        let shot = render::Shot::of(&frame, transparent);
        let surface = match shot.surfaces {
            true => crate::mesh::surface_bytes(frame.scene.layers),
            false => 0,
        };
        self.needs.insert(
            self.current,
            FrameNeed {
                size,
                demand: shot.demand(),
                slice: shot.slice,
            },
        );
        match self.exporting {
            true => self.replan_surface(device, queue, surface)?,
            false => self.fit(device, queue, surface)?,
        }
        let (mut target, _) = self.targets.take(
            self.current,
            device,
            &self.layouts,
            &self.present,
            size,
            self.demand.temporal,
        );
        let info = self.render(device, queue, &mut target, frame, shot);
        self.targets.put(target);
        info
    }

    pub fn poll_requests(
        &mut self,
        pending: &RequestSet,
        held: &RequestSet,
    ) -> Option<Arc<Requests>> {
        if !self.demand.volume {
            return None;
        }
        let delivery = self.delivery;
        let resources = self.resources.as_mut()?;
        self.residence.poll(plan::Poll {
            atlas: &mut resources.atlas,
            pyramid: &resources.pyramid,
            delivery,
            pending,
            held,
        })
    }

    pub fn requests_pending(&self) -> bool {
        self.demand.volume && self.residence.pending()
    }

    pub fn prefetch_pending(&self) -> bool {
        self.residence.prefetch_pending()
    }

    pub fn staging_room(&mut self) -> u64 {
        self.transfer.staging_room()
    }

    pub fn upload(&mut self, bricks: &[(BrickRequest, &PackedBrick)]) {
        let Self {
            resources,
            transfer,
            residence,
            ..
        } = self;
        let Some(resources) = resources.as_mut() else {
            return;
        };
        let uploaded = resources.upload(bricks, transfer, residence);
        if !uploaded.arrivals.is_empty() || uploaded.flood {
            self.arrivals.clear();
            self.arrivals.extend(uploaded.arrivals.iter().copied());
            self.arrival_flood = uploaded.flood;
            self.arrival_epoch = self.arrival_epoch.wrapping_add(1);
        }
        self.uploads += uploaded.written as u64;
        self.rewritten += uploaded.rewritten as u64;
        self.churned += uploaded.churned as u64;
        self.denied += uploaded.denied.len() as u64;
        self.dropped += uploaded.dropped.len() as u64;
        self.superseded += uploaded.superseded as u64;
        self.discarded += uploaded.discarded;
        if !uploaded.denied.is_empty() && self.exporting {
            self.deficit = self.deficit.max(uploaded.denied.len());
            let slot_bytes = self.resources.as_ref().map_or(0, |held| held.slot_bytes);
            if self
                .resources
                .as_ref()
                .is_some_and(|held| held.slots() < self.wanted)
            {
                self.reclaim = true;
            } else {
                self.degrade(slot_bytes);
            }
        }
        let mut unplaced = uploaded.dropped;
        unplaced.extend(uploaded.denied);
        self.residence.discard(&unplaced);
    }

    pub fn abandon(&mut self, requests: &[BrickRequest]) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        resources.abandon(requests, &mut self.residence);
    }

    pub fn retry(&mut self, requests: &[BrickRequest]) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        resources.forget_unavailable(requests);
        self.residence.retry(requests);
    }

    pub fn retry_all(&mut self) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        let mut times = self.times.values().copied().collect::<Vec<_>>();
        times.sort_unstable();
        times.dedup();
        for time in times {
            resources.forget_unavailable_time(time);
        }
        self.residence.retry_all();
    }

    pub fn set_profiling(&mut self, enabled: bool) {
        let Some(profiler) = self.profiler.as_mut() else {
            return;
        };
        profiler.set_enabled(enabled);
    }

    pub fn profiling(&self) -> bool {
        self.profiler.as_ref().is_some_and(Profiler::enabled)
    }

    pub fn worst_band(&self) -> Option<f32> {
        self.profiler.as_ref().and_then(Profiler::worst_march)
    }

    pub fn band_timing(&self) -> bool {
        self.profiler.as_ref().is_some_and(Profiler::banded)
    }

    pub fn profile(&mut self) -> Option<crate::Profile> {
        self.profiler.as_mut().and_then(Profiler::take_latest)
    }

    pub fn statistics(&self) -> Statistics {
        let (evictions, resident, times) = self.resources.as_ref().map_or((0, 0, 0), |resources| {
            (
                resources.atlas.evictions(),
                resources.atlas.occupied() as u64,
                resources.atlas.times(),
            )
        });
        let unavailable = self.info().view.unavailable as u64;
        let (residency, atlas, records, surfaces) =
            self.resources
                .as_ref()
                .map_or((self.budget, 0, 0, self.mesh_budget), |resources| {
                    (
                        self.budget
                            .saturating_add(self.frames)
                            .saturating_add(self.splat_budget())
                            .saturating_add(self.support()),
                        resources.atlas.bytes(),
                        resources.arena.bytes(),
                        self.mesh_budget,
                    )
                });
        let (prefetched, prefetch_hits) = self.residence.prefetch_counts();
        Statistics {
            plans: self.residence.plans(),
            waits: self.waits,
            uploads: self.uploads,
            rewritten: self.rewritten,
            churned: self.churned,
            denied: self.denied,
            dropped: self.dropped,
            superseded: self.superseded,
            discarded: self.discarded,
            evictions,
            copies: self.transferred.copies,
            textures: self.transferred.textures,
            columns: self.transferred.columns,
            bricks: self.transferred.bricks,
            chunks: self.transferred.chunks,
            staged: self.transferred.staged,
            payload: self.transferred.payload,
            prefetched,
            prefetch_hits,
            frames: self.frames,
            splats: self.splats.as_ref().map_or(0, SplatPasses::bytes),
            splat_instances: self.splats.as_ref().map_or(0, SplatPasses::instances),
            residency,
            atlas,
            resident,
            times,
            records,
            surfaces,
            unavailable,
        }
    }

    pub fn damage(&mut self, damages: &[Damage]) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        let scopes = resources.scopes(damages);
        if scopes.is_empty() {
            return;
        }
        resources.damage(&scopes, &mut self.residence);
        self.release_mask();
        self.residence.bump();
        self.targets.restart(self.current);
    }

    fn release_mask(&mut self) {
        let resources = self
            .resources
            .as_ref()
            .expect("an invalidation addresses a dataset");
        let count = reserve::brick_count(&resources.pyramid);
        if !self.exporting && self.wanted < count {
            self.wanted = count;
            self.residency_target = 0;
        }
    }

    pub fn request_pick(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
        point: [u32; 2],
    ) -> bool {
        if self.pick_pending(slot) {
            return false;
        }
        let Some(region) = self.viewports.get(&slot).copied() else {
            return false;
        };
        let inside = point[0] >= region[0]
            && point[0] < region[0] + region[2]
            && point[1] >= region[1]
            && point[1] < region[1] + region[3];
        if !inside {
            return false;
        }
        let offset = [point[0] - region[0], point[1] - region[1]];
        let Some(resources) = self.resources.as_ref() else {
            return false;
        };
        let Some(objects) = self
            .targets
            .current(slot)
            .map(|target| target.scene.depth_group())
        else {
            return false;
        };
        let group = resources.scene.group();
        let Self {
            meshes,
            splats,
            sections,
            volume: volume_pass,
            picks,
            sequence,
            sliced,
            ..
        } = self;
        let sliced = sliced.get(&slot).copied().unwrap_or_default();
        let pick = picks.entry(slot).or_default();
        let PickState {
            target: pick_target,
            readback: pick_readback,
            pending: pick_pending,
            issued: pick_issued,
            ranges: pick_ranges,
        } = pick;
        let target = PickTarget::ensure(device, pick_target);
        let readback = pick_readback
            .get_or_insert_with(|| Readback::new(device, "grana.pick.readback", PICK_ROW, 1));
        let Some(staging) = readback.reserve() else {
            return false;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.pick"),
        });
        if sliced {
            {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("grana.pick.section.pass"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: target.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: target.depth(),
                        depth_ops: Some(Operations {
                            load: LoadOp::Clear(1.0),
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(
                    -(offset[0] as f32),
                    -(offset[1] as f32),
                    region[2] as f32,
                    region[3] as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(0, 0, 1, 1);
                sections.draw_pick(&mut pass, group);
            }
            {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("grana.pick.pass"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: target.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: target.depth(),
                        depth_ops: Some(Operations {
                            load: LoadOp::Load,
                            store: StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_viewport(
                    -(offset[0] as f32),
                    -(offset[1] as f32),
                    region[2] as f32,
                    region[3] as f32,
                    0.0,
                    1.0,
                );
                pass.set_scissor_rect(0, 0, 1, 1);
                if let Some(splats) = splats.as_ref() {
                    splats.draw_pick_slice(&mut pass, group);
                }
            }
        } else {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("grana.pick.pass"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: target.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: target.depth(),
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_viewport(
                -(offset[0] as f32),
                -(offset[1] as f32),
                region[2] as f32,
                region[3] as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(0, 0, 1, 1);
            volume_pass.pick(
                &mut pass,
                crate::volume::PickFrame {
                    scene: resources.scene.group(),
                    level: &resources.level_group,
                    atlas: resources.atlas.group(),
                    object: objects,
                    occupancy: &resources.occupancy_group,
                },
            );
            if let Some(meshes) = meshes.as_ref() {
                meshes.draw_pick(&mut pass);
            }
            if let Some(splats) = splats.as_ref() {
                splats.draw_pick(&mut pass, group);
            }
        }
        readback.stage_pixel(&mut encoder, staging, target.color(), PICK_ROW);
        let submitted = queue.submit([encoder.finish()]);
        readback.submitted(submitted);
        readback.register();
        *pick_ranges = splats.as_ref().map(SplatPasses::ranges);
        *pick_pending = true;
        *pick_issued = *sequence;
        true
    }

    pub fn poll_pick(&mut self, device: &Device, slot: SlotId) -> Result<Option<PickId>, String> {
        let sequence = self.sequence;
        let Some(pick) = self.picks.get_mut(&slot) else {
            return Ok(None);
        };
        if !pick.pending {
            return Ok(None);
        }
        if sequence.wrapping_sub(pick.issued) > PICK_LIFETIME {
            pick.pending = false;
            pick.readback = None;
            pick.ranges = None;
            return Ok(Some(PickId::Expired));
        }
        let Some(readback) = pick.readback.as_mut() else {
            return Ok(None);
        };
        let Some(raw) = readback.take_with(device, Poll::Now, |_, bytes| pick::decode(bytes))?
        else {
            return Ok(None);
        };
        pick.pending = false;
        Ok(Some(match raw {
            pick::Raw::None => PickId::None,
            pick::Raw::Style(index) => PickId::Style(index),
            pick::Raw::Label { channel, label } => PickId::Label { channel, label },
            pick::Raw::Splat(index) => match pick.ranges.take().as_deref() {
                Some(ranges) => match SplatPasses::resolve(ranges, index) {
                    Some((key, level, index)) => PickId::Splat { key, level, index },
                    None => PickId::None,
                },
                None => PickId::None,
            },
        }))
    }

    pub fn pick_pending(&self, slot: SlotId) -> bool {
        self.picks.get(&slot).is_some_and(|pick| pick.pending)
    }

    pub fn present_only(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
        surface: &TextureView,
        exposure: f32,
        transparent: bool,
    ) -> Result<bool, String> {
        assert!(
            exposure.is_finite() && exposure > 0.0,
            "an exposure scales radiance by a positive factor"
        );
        let Some(viewport) = self.viewports.get(&slot).copied() else {
            return Ok(false);
        };
        let Some(region) = self.regions.get(&slot).copied() else {
            return Ok(false);
        };
        let Some(target) = self.targets.current(slot) else {
            return Ok(false);
        };
        if target.camera.is_none() {
            return Ok(false);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.present.only"),
        });
        self.transfer.encode(&mut encoder);
        self.present.write(
            &mut self.transfer,
            &mut encoder,
            exposure,
            transparent,
            resolve::coverage(region, target.size),
        );
        self.present
            .present(&mut encoder, surface, &target.present_group, viewport);
        let (counters, _) = self.transfer.submit(encoder, queue)?;
        self.transferred += counters;
        Ok(true)
    }

    pub fn present_picture(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
        picture: &TextureView,
        exposure: f32,
        transparent: bool,
    ) -> Result<(), String> {
        let target = self
            .targets
            .current(slot)
            .ok_or_else(|| "the slot holds no drawn frame to present".to_string())?;
        let size = target.size;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.picture"),
        });
        self.transfer.encode(&mut encoder);
        self.present
            .write_wide(&mut self.transfer, &mut encoder, exposure, transparent);
        self.present.quantize(
            &mut encoder,
            picture,
            &target.present_group,
            [0, 0, size[0], size[1]],
        );
        let (counters, _) = self.transfer.submit(encoder, queue)?;
        self.transferred += counters;
        Ok(())
    }

    pub fn picture<R>(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
        exposure: f32,
        transparent: bool,
        read: impl FnOnce(crate::Pixels<'_>) -> R,
    ) -> Result<R, String> {
        let size = self
            .targets
            .current(slot)
            .ok_or_else(|| "the slot holds no drawn frame to present".to_string())?
            .size;
        let texture = crate::image::target(device, size);
        let view = texture.create_view(&TextureViewDescriptor::default());
        self.present_picture(device, queue, slot, &view, exposure, transparent)?;
        crate::image::read(device, queue, &texture, size, read)
    }
}

fn export_budget(
    total: u64,
    frame: budget::FrameBudget,
    surface: u64,
) -> Result<(u64, u64, u64), String> {
    if total == 0 {
        return Err("a renderer needs a positive texture budget".to_string());
    }
    let frames = budget::images(frame.size, frame.demand, false).saturating_add(budget::fragments(
        frame.size,
        frame.demand,
        false,
        crate::fragment::LAYER_MIN,
    ));
    let splats = budget::splat_reservation(total, frame.demand);
    if frames.saturating_add(splats).saturating_add(surface) >= total {
        return Err(format!(
            "a {} × {} export needs {:.1} MiB of frame targets, {:.1} MiB of splats and {:.1} MiB of surfaces, above the {:.1} MiB render budget; lower the export resolution",
            frame.size[0],
            frame.size[1],
            frames as f64 / (1u64 << 20) as f64,
            splats as f64 / (1u64 << 20) as f64,
            surface as f64 / (1u64 << 20) as f64,
            total as f64 / (1u64 << 20) as f64
        ));
    }
    Ok((
        frames,
        splats,
        total
            .saturating_sub(frames)
            .saturating_sub(splats)
            .saturating_sub(surface),
    ))
}

fn split_budget(
    total: u64,
    needs: &[FrameNeed],
    surface: u64,
    least: u64,
) -> Result<(u64, u64, u64), String> {
    assert!(
        !needs.is_empty(),
        "a frame budget covers at least one declared slot"
    );
    let size = needs
        .iter()
        .map(|need| need.size)
        .fold([0, 0], |held, size| {
            [held[0].max(size[0]), held[1].max(size[1])]
        });
    let demand = needs
        .iter()
        .fold(budget::Demand::none(), |held, need| held.union(need.demand));
    let base = needs
        .iter()
        .map(|need| budget::images(need.size, need.demand, need.slice))
        .sum::<u64>();
    let translucent = needs
        .iter()
        .filter(|need| need.demand.transparent && !need.slice)
        .collect::<Vec<_>>();
    let fragments_at = |layers: u64| {
        translucent
            .iter()
            .map(|need| crate::fragment::layered(need.size, layers))
            .sum::<u64>()
    };
    let min_fragment = fragments_at(crate::fragment::LAYER_MIN);
    let min_frames = base.saturating_add(min_fragment);
    let splats = budget::splat_reservation(total, demand);
    if min_frames.saturating_add(splats).saturating_add(surface) >= total {
        return Err(format!(
            "a {} × {} view needs {:.1} MiB of frame targets, {:.1} MiB of splats and {:.1} MiB of surfaces, above the {:.1} MiB render budget; shorten the window or close running analyses",
            size[0],
            size[1],
            min_frames as f64 / (1u64 << 20) as f64,
            splats as f64 / (1u64 << 20) as f64,
            surface as f64 / (1u64 << 20) as f64,
            total as f64 / (1u64 << 20) as f64
        ));
    }
    let layers = if translucent.is_empty() {
        crate::fragment::LAYER_MIN
    } else {
        let allowance = total
            .saturating_sub(base)
            .saturating_sub(splats)
            .saturating_sub(surface)
            .saturating_sub(least);
        (crate::fragment::LAYER_MIN..=crate::fragment::LAYER_LIMIT)
            .rev()
            .find(|&layers| fragments_at(layers) <= allowance)
            .unwrap_or(crate::fragment::LAYER_MIN)
    };
    let frames = base.saturating_add(fragments_at(layers));
    if frames.saturating_add(splats).saturating_add(surface) >= total {
        return Err(format!(
            "a {} × {} view needs {:.1} MiB of frame targets, {:.1} MiB of splats and {:.1} MiB of surfaces, above the {:.1} MiB render budget; shorten the window or close running analyses",
            size[0],
            size[1],
            frames as f64 / (1u64 << 20) as f64,
            splats as f64 / (1u64 << 20) as f64,
            surface as f64 / (1u64 << 20) as f64,
            total as f64 / (1u64 << 20) as f64
        ));
    }
    Ok((
        frames,
        layers,
        total
            .saturating_sub(frames)
            .saturating_sub(splats)
            .saturating_sub(surface),
    ))
}

fn same_layout(held: &Pyramid, pyramid: &Pyramid) -> bool {
    held.levels() == pyramid.levels()
        && held.frame_count() == pyramid.frame_count()
        && held.channel_count() == pyramid.channel_count()
        && held.brick_bytes() == pyramid.brick_bytes()
}

pub(super) fn ensure_brick(
    bricks: &mut [Option<BrickTable>],
    source: Level,
    level: usize,
    atlas: [u32; 3],
    arena: &BrickArena,
) {
    if bricks[level].is_none() {
        bricks[level] = Some(BrickTable::new(level, source, atlas, arena.base(level)));
    }
}

pub(super) fn dummy_texture(device: &Device, queue: &Queue) -> TextureView {
    let texture: Texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.atlas.dummy"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::Rgba16Unorm,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        cast_slice(&DUMMY_VOXEL),
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size_of::<[u16; PACK]>() as u32),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&TextureViewDescriptor {
        label: Some("grana.atlas.dummy.view"),
        ..Default::default()
    })
}

pub(super) fn dummy_label_texture(device: &Device, queue: &Queue) -> TextureView {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some("grana.atlas.label.dummy"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D3,
        format: TextureFormat::R32Uint,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: TextureAspect::All,
        },
        &0u32.to_le_bytes(),
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size_of::<u32>() as u32),
            rows_per_image: Some(1),
        },
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&TextureViewDescriptor {
        label: Some("grana.atlas.label.dummy.view"),
        ..Default::default()
    })
}
