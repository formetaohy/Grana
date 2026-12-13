use std::sync::Arc;

use grana_display::CameraState;
use grana_gpu::{Ledger, Pipelines};
use grana_object::ObjectId;
use grana_render::{Delivery, FrameInfo, PickId, Renderer, Requests, SlotId};
use grana_scene::{Item, Selection};
use grana_volume::{BrickRequest, Clip, Damage, PackedBrick, Pyramid, Region, RequestSet};
use wgpu::{Device, Queue, TextureFormat, TextureView};

use crate::frame::{self, View};
use crate::image::ViewportImage;
use crate::splat::SplatMembers;
use crate::view::{self, Cache, KeyCache, LabelRows, PickRows, RenderedScene};

#[derive(Clone, Copy, PartialEq)]
struct Content {
    slot: SlotId,
    scene: u64,
    overlays: u64,
    camera: CameraState,
    tile: Option<grana_display::Tile>,
    region: Region,
    clip: Clip,
    exposure: u32,
    size: [u32; 2],
    generation: u64,
}

impl Content {
    fn same_structure(&self, other: &Self) -> bool {
        self.slot == other.slot
            && self.scene == other.scene
            && self.overlays == other.overlays
            && self.camera == other.camera
            && self.tile == other.tile
            && self.region == other.region
            && self.clip == other.clip
            && self.size == other.size
            && self.generation == other.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    Hit(Selection),
    Seed,
    Miss,
    Abandoned,
}

#[derive(Clone, Default)]
struct Identities {
    picks: Vec<PickRows>,
    labels: Vec<LabelRows>,
    members: Vec<SplatMembers>,
}

struct Prepared {
    topology: u64,
    classification: u64,
    appearance: u64,
    display: u64,
    targets: Arc<view::Targets>,
    rendered: RenderedScene,
}

struct Plan {
    topology: u64,
    classification: u64,
    targets: Arc<view::Targets>,
}

impl Plan {
    fn holds(&self, keys: view::Key, targets: &view::Targets) -> bool {
        self.topology == keys.topology()
            && self.classification == keys.classification()
            && self.targets.as_ref() == targets
    }
}

struct Failure {
    content: Content,
    detail: String,
}

pub struct Engine {
    renderer: Renderer,
    slot: SlotId,
    pending_pick: Option<Identities>,
    prepared: Option<Prepared>,
    plan: Option<Plan>,
    cache: Cache,
    keys: KeyCache,
    image: Option<ViewportImage>,
    readback: Option<grana_gpu::Readback>,
    content: Option<Content>,
    settled: Option<(Content, u64)>,
    failure: Option<Failure>,
    generation: u64,
    image_revision: u64,
    info: FrameInfo,
}

impl Engine {
    pub fn new(
        device: &Device,
        queue: &Queue,
        format: TextureFormat,
        ledger: &Arc<Ledger>,
        pipelines: &Pipelines,
    ) -> Result<Self, String> {
        Ok(Self {
            renderer: Renderer::new(device, queue, format, ledger, pipelines)?,
            slot: SlotId::PRIMARY,
            pending_pick: None,
            prepared: None,
            plan: None,
            cache: Cache::new(),
            keys: KeyCache::new(),
            image: None,
            readback: None,
            content: None,
            settled: None,
            failure: None,
            generation: 0,
            image_revision: 0,
            info: FrameInfo::default(),
        })
    }

    pub fn set_dataset(
        &mut self,
        device: &Device,
        pyramid: &Pyramid,
        budget: u64,
        size: [u32; 2],
        demand: grana_render::Demand,
    ) -> Result<(), String> {
        assert!(budget > 0, "the engine keeps a positive texture budget");
        self.renderer
            .set_dataset(device, pyramid, budget, size, demand)?;
        self.pending_pick = None;
        self.prepared = None;
        self.plan = None;
        self.cache.clear();
        self.keys.clear();
        self.content = None;
        self.settled = None;
        self.failure = None;
        self.info = FrameInfo::default();
        Ok(())
    }

    pub fn holds(&self, pyramid: &Pyramid) -> bool {
        self.renderer.holds(pyramid)
    }

    pub fn invalidate(&mut self, pyramid: &Pyramid) {
        self.renderer.invalidate(pyramid);
        self.generation = self.renderer.generation();
        self.pending_pick = None;
        self.content = None;
        self.settled = None;
        self.failure = None;
        self.info = FrameInfo::default();
    }

    pub fn restart_capture(&mut self) {
        self.renderer.restart();
        self.content = None;
        self.settled = None;
        self.failure = None;
        self.info = FrameInfo::default();
    }

    pub fn damage(&mut self, damages: &[Damage]) {
        self.renderer.damage(damages);
        self.generation = self.renderer.generation();
    }

    pub fn requests_pending(&self) -> bool {
        self.renderer.requests_pending()
    }

    pub fn prefetch_pending(&self) -> bool {
        self.renderer.prefetch_pending()
    }

    pub fn poll_requests(
        &mut self,
        pending: &RequestSet,
        held: &RequestSet,
    ) -> Option<Arc<Requests>> {
        self.renderer.poll_requests(pending, held)
    }

    pub fn retry(&mut self, requests: &[BrickRequest]) {
        self.renderer.retry(requests);
    }

    pub fn retry_all(&mut self) {
        self.renderer.retry_all();
    }

    pub fn staging_room(&mut self) -> u64 {
        self.renderer.staging_room()
    }

    pub fn upload(&mut self, bricks: &[(BrickRequest, PackedBrick)]) {
        let held = bricks
            .iter()
            .map(|(request, packed)| (*request, packed))
            .collect::<Vec<_>>();
        self.renderer.upload(&held);
        self.generation = self.renderer.generation();
    }

    pub fn abandon(&mut self, requests: &[BrickRequest]) {
        self.renderer.abandon(requests);
        self.generation = self.renderer.generation();
    }

    pub fn statistics(&self) -> grana_render::Statistics {
        self.renderer.statistics()
    }

    pub fn set_profiling(&mut self, enabled: bool) {
        self.renderer.set_profiling(enabled);
    }

    pub fn profiling(&self) -> bool {
        self.renderer.profiling()
    }

    pub fn profile(&mut self) -> Option<grana_render::Profile> {
        self.renderer.profile()
    }

    pub fn draw(&mut self, device: &Device, queue: &Queue, view: View<'_>) -> Result<(), String> {
        if view.size[0] == 0 || view.size[1] == 0 {
            return Err("a viewport covers at least one pixel".to_string());
        }
        self.slot = view.slot;
        self.renderer.set_exporting(false);
        let keys = self.keys.key(view.scene);
        let content = self.content_of(&view, keys);
        if self.settled == Some((content, self.info.stamp)) && self.resolved(view.delivery) {
            return Ok(());
        }
        self.settled = None;
        if let Some(previous) = self.content
            && previous.exposure != content.exposure
            && previous.same_structure(&content)
            && self.represent(device, queue, view.scene.exposure)?
        {
            self.content = Some(content);
            return Ok(());
        }
        if let Some(failure) = self.failure.as_ref().filter(|held| held.content == content) {
            return Err(failure.detail.clone());
        }
        match self.render(device, queue, view, keys, content) {
            Ok(()) => {
                self.failure = None;
                Ok(())
            }
            Err(detail) => {
                self.failure = Some(Failure {
                    content,
                    detail: detail.clone(),
                });
                self.info = FrameInfo::default();
                Err(detail)
            }
        }
    }

    fn content_of(&self, view: &View<'_>, keys: view::Key) -> Content {
        Content {
            slot: view.slot,
            scene: keys.digest(),
            overlays: grana_render::overlay_digest(view.overlays),
            camera: view.camera.state(),
            tile: view.camera.tile(),
            region: view.scene.region,
            clip: view.scene.clip,
            exposure: view.scene.exposure.to_bits(),
            size: view.size,
            generation: self.generation,
        }
    }

    fn render(
        &mut self,
        device: &Device,
        queue: &Queue,
        view: View<'_>,
        keys: view::Key,
        content: Content,
    ) -> Result<(), String> {
        let size = view.size;
        if self.image.as_ref().is_none_or(|image| image.size != size) {
            self.image = Some(ViewportImage::new(device, size, self.renderer.format()));
        }
        let targets = view::plan_with(
            view.scene,
            Some(view::Lens {
                camera: view.camera,
                height: size[1],
            }),
            &mut self.cache,
        )?;
        let detail = match &self.plan {
            Some(plan) if plan.holds(keys, &targets) => Arc::clone(&plan.targets),
            _ => {
                let targets = Arc::new(targets);
                self.plan = Some(Plan {
                    topology: keys.topology(),
                    classification: keys.classification(),
                    targets: Arc::clone(&targets),
                });
                targets
            }
        };
        if self.prepared.as_ref().is_none_or(|prepared| {
            prepared.topology != keys.topology()
                || prepared.classification != keys.classification()
                || prepared.targets.as_ref() != detail.as_ref()
        }) {
            let budget = self.renderer.splat_budget();
            let rendered = view::frame(view.scene, &detail, &mut self.cache, budget)?;
            self.prepared = Some(Prepared {
                topology: keys.topology(),
                classification: keys.classification(),
                appearance: keys.appearance(),
                display: keys.display(),
                targets: detail,
                rendered,
            });
        } else if let Some(prepared) = self.prepared.as_mut()
            && (prepared.appearance != keys.appearance() || prepared.display != keys.display())
        {
            prepared.appearance = keys.appearance();
            prepared.display = keys.display();
            let budget = self.renderer.splat_budget();
            prepared.rendered =
                view::frame(view.scene, &prepared.targets, &mut self.cache, budget)?;
        }
        let info = {
            let Self {
                renderer,
                prepared,
                image,
                ..
            } = self;
            let prepared = prepared.as_ref().expect("the rendered scene is ready");
            let image = image.as_ref().expect("the viewport image is ready");
            frame::draw(
                renderer,
                device,
                queue,
                frame::Draw {
                    target: &image.view,
                    view: View {
                        slot: view.slot,
                        scene: view.scene,
                        camera: view.camera,
                        size,
                        delivery: view.delivery,
                        overlays: view.overlays,
                    },
                },
                &prepared.rendered,
            )?
        };
        self.info = info;
        self.content = Some(content);
        self.settled = self
            .resolved(view.delivery)
            .then_some((content, info.stamp));
        if info.drawn {
            self.image_revision = self.image_revision.wrapping_add(1);
        }
        Ok(())
    }

    fn represent(&mut self, device: &Device, queue: &Queue, exposure: f32) -> Result<bool, String> {
        let Some(image) = self.image.as_ref() else {
            return Ok(false);
        };
        if !self
            .renderer
            .present_only(device, queue, self.slot, &image.view, exposure, false)?
        {
            return Ok(false);
        }
        self.image_revision = self.image_revision.wrapping_add(1);
        Ok(true)
    }

    pub fn view(&self) -> Option<&TextureView> {
        self.image.as_ref().map(|image| &image.view)
    }

    pub fn read_image(
        &mut self,
        device: &Device,
        queue: &Queue,
    ) -> Result<(Vec<u8>, [u32; 2]), String> {
        let image = self
            .image
            .as_ref()
            .ok_or_else(|| "the engine has not drawn a frame".to_string())?;
        let size = image.size;
        let stride = grana_render::picture_stride(size[0]);
        let bytes = stride * u64::from(size[1]);
        if self
            .readback
            .as_ref()
            .is_none_or(|readback| readback.bytes() != bytes)
        {
            self.readback = Some(grana_gpu::Readback::new(
                device,
                "grana.engine.readback",
                bytes,
                1,
            ));
        }
        let readback = self.readback.as_mut().expect("the readback ring exists");
        let slot = readback
            .reserve()
            .ok_or_else(|| "the engine readback ring stalled".to_string())?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.engine.readback"),
        });
        readback.stage_image(&mut encoder, slot, &image.texture, size, stride);
        let submitted = queue.submit([encoder.finish()]);
        readback.submitted(submitted);
        readback.register();
        let padded = readback
            .take_with(device, grana_gpu::Poll::Await, |_, mapped| mapped.to_vec())?
            .ok_or_else(|| "the awaited readback did not resolve".to_string())?;
        if stride == u64::from(size[0]) * 4 {
            return Ok((padded, size));
        }
        let row = size[0] as usize * 4;
        let mut pixels = Vec::with_capacity(row * size[1] as usize);
        for y in 0..size[1] as usize {
            let start = y * stride as usize;
            pixels.extend_from_slice(&padded[start..start + row]);
        }
        Ok((pixels, size))
    }

    pub fn read_streams(
        &mut self,
        device: &Device,
        queue: &Queue,
    ) -> Result<grana_render::Streams, String> {
        self.renderer.read_streams(device, queue, self.slot)
    }

    pub fn sampled(
        &mut self,
        device: &Device,
        queue: &Queue,
    ) -> Result<grana_render::Sampled, String> {
        self.renderer.sampled(device, queue)
    }

    pub fn image_revision(&self) -> u64 {
        self.image_revision
    }

    pub fn info(&self) -> FrameInfo {
        self.info
    }

    pub fn set_level_pin(&mut self, pin: Option<usize>) {
        self.renderer.set_level_pin(pin);
    }

    pub fn cadence(&self) -> grana_render::Cadence {
        self.renderer.cadence()
    }

    pub fn reset_cadence(&mut self) {
        self.renderer.reset_cadence();
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_ref().map(|failure| failure.detail.as_str())
    }

    fn resolved(&self, delivery: Delivery) -> bool {
        let info = self.info;
        if self.image.is_none()
            || !info.drawn
            || info.stamp == 0
            || info.stamp != self.renderer.stamp()
        {
            return false;
        }
        if delivery.awaits() {
            return !info.fading;
        }
        info.terminal() && !info.fading && info.settled
    }

    pub fn request_pick(&mut self, device: &Device, queue: &Queue, point: [u32; 2]) -> bool {
        if self.pending_pick.is_some() {
            return false;
        }
        let Some(image) = self.image.as_ref() else {
            return false;
        };
        if point[0] >= image.size[0] || point[1] >= image.size[1] {
            return false;
        }
        let Self {
            renderer,
            pending_pick,
            prepared,
            ..
        } = self;
        let Some(prepared) = prepared.as_ref() else {
            return false;
        };
        if !renderer.request_pick(device, queue, self.slot, point) {
            return false;
        }
        *pending_pick = Some(Identities {
            picks: prepared.rendered.picks().to_vec(),
            labels: prepared.rendered.label_rows().to_vec(),
            members: prepared.rendered.members.clone(),
        });
        true
    }

    pub fn poll_pick(&mut self, device: &Device) -> Result<Option<Picked>, String> {
        if self.pending_pick.is_none() {
            return Ok(None);
        }
        let Some(pick) = self.renderer.poll_pick(device, self.slot)? else {
            return Ok(None);
        };
        let identities = self.pending_pick.take().expect("the pick was pending");
        let picked = match pick {
            PickId::None => Picked::Miss,
            PickId::Expired => Picked::Abandoned,
            PickId::Style(index) => identities
                .picks
                .iter()
                .find_map(|rows| rows.resolve(index))
                .map_or(Picked::Miss, Picked::Hit),
            PickId::Label(index) => identities
                .labels
                .iter()
                .find_map(|rows| rows.resolve(index))
                .map_or(Picked::Miss, Picked::Hit),
            PickId::Splat { key, level, index } => {
                let members = identities
                    .members
                    .iter()
                    .find(|members| members.key() == key);
                match members.and_then(|members| members.resolve(level, index)) {
                    Some((_, crate::spot::STANDALONE)) => Picked::Seed,
                    Some((set, member)) => match ObjectId::from_raw(member) {
                        Some(id) => Picked::Hit(Selection {
                            set,
                            item: Item::Object(id),
                        }),
                        None => Picked::Miss,
                    },
                    None => Picked::Miss,
                }
            }
        };
        Ok(Some(picked))
    }

    pub fn pick_pending(&self) -> bool {
        self.pending_pick.is_some()
    }
}
