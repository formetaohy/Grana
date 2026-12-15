use std::collections::HashMap;
use std::sync::Arc;

use grana_display::CameraState;
use grana_gpu::{Ledger, Pipelines};
use grana_object::ObjectId;
use grana_render::{FrameInfo, PickId, Renderer, Requests, SlotId};
use grana_scene::{Item, Selection};
use grana_volume::{BrickRequest, Clip, Damage, PackedBrick, Pyramid, Region, RequestSet};
use wgpu::{Device, Queue, TextureFormat, TextureView};

use crate::frame::{self, View};
use crate::image::ViewportImage;
use crate::splat::SplatMembers;
use crate::view::{self, Cache, KeyCache, LabelRows, PickRows, RenderedScene};

#[derive(Clone, Copy, PartialEq)]
struct Content {
    scene: u64,
    overlays: u64,
    camera: CameraState,
    tile: Option<grana_display::Tile>,
    region: Region,
    clip: Clip,
    exposure: u32,
    size: [u32; 2],
    generation: u64,
    pin: Option<usize>,
    delivery: grana_render::Delivery,
}

impl Content {
    fn same_structure(&self, other: &Self) -> bool {
        self.scene == other.scene
            && self.overlays == other.overlays
            && self.camera == other.camera
            && self.tile == other.tile
            && self.region == other.region
            && self.clip == other.clip
            && self.size == other.size
            && self.generation == other.generation
            && self.pin == other.pin
            && self.delivery == other.delivery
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
    detail: String,
}

#[derive(Default)]
struct Slot {
    image: Option<ViewportImage>,
    prepared: Option<Prepared>,
    plan: Option<Plan>,
    content: Option<Content>,
    settled: Option<(Content, u64)>,
    failure: Option<Failure>,
    pending_pick: Option<Identities>,
    revision: u64,
    info: FrameInfo,
}

impl Slot {
    fn reset(&mut self) {
        *self = Self::default();
    }
}

fn hollow_indices(words: &[u64]) -> Vec<u32> {
    let mut indices = Vec::new();
    for (position, word) in words.iter().enumerate() {
        let mut bits = *word;
        while bits != 0 {
            indices.push(
                u32::try_from(position * u64::BITS as usize + bits.trailing_zeros() as usize)
                    .expect("a hollow brick index fits the grid it lies in"),
            );
            bits &= bits - 1;
        }
    }
    indices
}

pub struct Engine {
    renderer: Renderer,
    slots: HashMap<SlotId, Slot>,
    cache: Cache,
    keys: KeyCache,
    readback: Option<grana_gpu::Readback>,
    generation: u64,
    pin: Option<usize>,
    hollow_archive: Option<Arc<grana_image::Image>>,
    hollow_seeded: HashMap<u32, u64>,
    hollow_seed: Vec<(u32, usize, Vec<u32>)>,
    hollow_saved_known: u64,
    hollow_saved_digest: u64,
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
            slots: HashMap::from([(SlotId::PRIMARY, Slot::default())]),
            cache: Cache::new(),
            keys: KeyCache::new(),
            readback: None,
            generation: 0,
            pin: None,
            hollow_archive: None,
            hollow_seeded: HashMap::new(),
            hollow_seed: Vec::new(),
            hollow_saved_known: 0,
            hollow_saved_digest: 0,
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
        self.generation = self.renderer.generation();
        self.cache.clear();
        self.keys.clear();
        self.renderer.seed_hollow(Vec::new());
        self.hollow_archive = None;
        self.hollow_seeded.clear();
        self.hollow_seed.clear();
        self.hollow_saved_known = 0;
        self.hollow_saved_digest = 0;
        for slot in self.slots.values_mut() {
            slot.reset();
        }
        Ok(())
    }

    pub fn attach_hollow(&mut self, image: Arc<grana_image::Image>) {
        assert!(
            self.renderer.holds(image.pyramid()),
            "a hollow archive serves the dataset the engine holds"
        );
        self.hollow_archive = Some(image);
        self.hollow_seeded.clear();
        self.hollow_seed.clear();
        self.hollow_saved_known = self.renderer.hollow_known();
        self.hollow_saved_digest = self.renderer.hollow_digest();
    }

    pub fn drop_slot(&mut self, slot: SlotId) {
        assert!(slot != SlotId::PRIMARY, "the primary slot never drops");
        self.slots.remove(&slot);
        self.renderer.drop_slot(slot);
    }

    pub fn reconcile_slots(&mut self, active: usize) {
        let dropping = self
            .slots
            .keys()
            .copied()
            .filter(|slot| *slot != SlotId::PRIMARY && slot.index() as usize >= active)
            .collect::<Vec<_>>();
        for slot in dropping {
            self.drop_slot(slot);
        }
    }

    pub fn holds(&self, pyramid: &Pyramid) -> bool {
        self.renderer.holds(pyramid)
    }

    pub fn invalidate(&mut self, pyramid: &Pyramid) {
        self.renderer.invalidate(pyramid);
        self.generation = self.renderer.generation();
        for slot in self.slots.values_mut() {
            slot.reset();
        }
    }

    pub fn restart_capture(&mut self) {
        self.renderer.restart();
        for slot in self.slots.values_mut() {
            slot.content = None;
            slot.settled = None;
            slot.failure = None;
            slot.info = FrameInfo::default();
        }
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
        let slot_id = view.slot;
        let time = view.scene.time();
        let unwarped =
            !view.scene.registration().aligned() && view.scene.drift_warps(time).identity();
        self.seed_hollow_time(time, unwarped);
        let outcome = self.draw_frame(device, queue, view);
        if outcome.is_ok() {
            self.archive_hollow(slot_id, unwarped);
        }
        outcome
    }

    fn seed_hollow_time(&mut self, time: u32, unwarped: bool) {
        if !unwarped {
            return;
        }
        let Some(image) = self.hollow_archive.clone() else {
            return;
        };
        let current = self.renderer.hollow_digest_at(time);
        if self.hollow_seeded.get(&time) == Some(&current) {
            return;
        }
        if self.renderer.hollow_holds_time(time) {
            self.hollow_seeded.insert(time, current);
            return;
        }
        let mut pending = Vec::new();
        for level in 0..image.pyramid().level_count() {
            if self
                .hollow_seed
                .iter()
                .any(|(held, held_level, _)| *held == time && *held_level == level)
            {
                continue;
            }
            if let Some(words) = image.hollow(level, time) {
                pending.push((time, level, hollow_indices(&words)));
            }
        }
        if !pending.is_empty() {
            self.hollow_seed.extend(pending);
        }
        if self.hollow_seed.iter().any(|(held, _, _)| *held == time) {
            let accumulated = self.hollow_seed.clone();
            self.renderer.seed_hollow(accumulated);
        }
        self.hollow_seeded
            .insert(time, self.renderer.hollow_digest_at(time));
        self.hollow_saved_known = self.renderer.hollow_known();
        self.hollow_saved_digest = self.renderer.hollow_digest();
    }

    fn archive_hollow(&mut self, slot_id: SlotId, unwarped: bool) {
        if !unwarped {
            return;
        }
        let Some(image) = self.hollow_archive.clone() else {
            return;
        };
        if self.renderer.hollow_known() == self.hollow_saved_known {
            return;
        }
        let info = self.info(slot_id);
        if !(info.complete() && info.settled) {
            return;
        }
        let digest = self.renderer.hollow_digest();
        if digest == self.hollow_saved_digest {
            self.hollow_saved_known = self.renderer.hollow_known();
            return;
        }
        for (time, level, words) in self.renderer.hollow_words() {
            image.save_hollow(level, time, &words);
        }
        self.hollow_saved_digest = digest;
        self.hollow_saved_known = self.renderer.hollow_known();
    }

    fn draw_frame(&mut self, device: &Device, queue: &Queue, view: View<'_>) -> Result<(), String> {
        if view.size[0] == 0 || view.size[1] == 0 {
            return Err("a viewport covers at least one pixel".to_string());
        }
        self.renderer.set_exporting(false);
        let slot_id = view.slot;
        let keys = self.keys.key(view.scene);
        let content = self.content_of(&view, keys);
        if self
            .slots
            .get(&slot_id)
            .is_some_and(|slot| slot.settled == Some((content, slot.info.stamp)))
            && self.resolved(slot_id)
        {
            return Ok(());
        }
        {
            let slot = self.slots.entry(slot_id).or_default();
            slot.settled = None;
            let exposure_only = slot.content.is_some_and(|previous| {
                previous.exposure != content.exposure && previous.same_structure(&content)
            }) && slot.image.is_some();
            if exposure_only {
                let image = slot.image.as_ref().expect("the shortcut needs an image");
                if self.renderer.present_only(
                    device,
                    queue,
                    slot_id,
                    &image.view,
                    view.scene.exposure,
                    false,
                )? {
                    slot.content = Some(content);
                    slot.revision = slot.revision.wrapping_add(1);
                    return Ok(());
                }
            }
        }
        match self.render(device, queue, view, keys, content) {
            Ok(()) => {
                self.slots
                    .get_mut(&slot_id)
                    .expect("a drawn slot exists")
                    .failure = None;
                Ok(())
            }
            Err(detail) => {
                let slot = self.slots.entry(slot_id).or_default();
                slot.failure = Some(Failure {
                    detail: detail.clone(),
                });
                slot.info = FrameInfo::default();
                Err(detail)
            }
        }
    }

    fn content_of(&self, view: &View<'_>, keys: view::Key) -> Content {
        Content {
            scene: keys.digest(),
            overlays: grana_render::overlay_digest(view.overlays),
            camera: view.camera.state(),
            tile: view.camera.tile(),
            region: view.scene.region,
            clip: view.scene.clip,
            exposure: view.scene.exposure.to_bits(),
            size: view.size,
            generation: self.generation,
            pin: self.pin,
            delivery: view.delivery,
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
        let targets = view::plan_with(
            view.scene,
            Some(view::Lens {
                camera: view.camera,
                height: size[1],
            }),
            &mut self.cache,
        )?;
        let slot = self.slots.entry(view.slot).or_default();
        if slot.image.as_ref().is_none_or(|image| image.size != size) {
            slot.image = Some(ViewportImage::new(device, size, self.renderer.format()));
        }
        let detail = match &slot.plan {
            Some(plan) if plan.holds(keys, &targets) => Arc::clone(&plan.targets),
            _ => {
                let targets = Arc::new(targets);
                slot.plan = Some(Plan {
                    topology: keys.topology(),
                    classification: keys.classification(),
                    targets: Arc::clone(&targets),
                });
                targets
            }
        };
        if slot.prepared.as_ref().is_none_or(|prepared| {
            prepared.topology != keys.topology()
                || prepared.classification != keys.classification()
                || prepared.targets.as_ref() != detail.as_ref()
        }) {
            let budget = self.renderer.splat_budget();
            let rendered = view::frame(view.scene, &detail, &mut self.cache, budget)?;
            slot.prepared = Some(Prepared {
                topology: keys.topology(),
                classification: keys.classification(),
                appearance: keys.appearance(),
                display: keys.display(),
                targets: detail,
                rendered,
            });
        } else if let Some(prepared) = slot.prepared.as_mut()
            && (prepared.appearance != keys.appearance() || prepared.display != keys.display())
        {
            prepared.appearance = keys.appearance();
            prepared.display = keys.display();
            let budget = self.renderer.splat_budget();
            prepared.rendered =
                view::frame(view.scene, &prepared.targets, &mut self.cache, budget)?;
        }
        let slot = self
            .slots
            .get_mut(&view.slot)
            .expect("the slot is prepared");
        let prepared = slot.prepared.as_ref().expect("the rendered scene is ready");
        let image = slot.image.as_ref().expect("the viewport image is ready");
        let info = frame::draw(
            &mut self.renderer,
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
        )?;
        {
            let slot = self.slots.get_mut(&view.slot).expect("the slot is drawn");
            slot.info = info;
            slot.content = Some(content);
        }
        let resolved = self.resolved(view.slot);
        let slot = self.slots.get_mut(&view.slot).expect("the slot is drawn");
        slot.settled = resolved.then_some((content, info.stamp));
        if info.drawn {
            slot.revision = slot.revision.wrapping_add(1);
        }
        Ok(())
    }

    fn resolved(&self, id: SlotId) -> bool {
        let Some(slot) = self.slots.get(&id) else {
            return false;
        };
        let info = slot.info;
        if slot.image.is_none()
            || !info.drawn
            || info.stamp == 0
            || info.stamp != self.renderer.stamp(id)
        {
            return false;
        }
        info.complete() && info.settled
    }

    pub fn view(&self, slot: SlotId) -> Option<&TextureView> {
        self.slots
            .get(&slot)
            .and_then(|slot| slot.image.as_ref())
            .map(|image| &image.view)
    }

    pub fn read_image(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
    ) -> Result<(Vec<u8>, [u32; 2]), String> {
        let image = self
            .slots
            .get(&slot)
            .and_then(|slot| slot.image.as_ref())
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
        let stage = readback
            .reserve()
            .ok_or_else(|| "the engine readback ring stalled".to_string())?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("grana.engine.readback"),
        });
        readback.stage_image(&mut encoder, stage, &image.texture, size, stride);
        let submitted = queue.submit([encoder.finish()]);
        readback.submitted(submitted);
        readback.register();
        let padded = readback
            .take_with(device, grana_gpu::Poll::Await, |_, mapped| mapped.to_vec())?
            .ok_or_else(|| "the awaited readback did not resolve".to_string())?;
        let pixels = if stride == u64::from(size[0]) * 4 {
            padded
        } else {
            let row = size[0] as usize * 4;
            let mut stripped = Vec::with_capacity(row * size[1] as usize);
            for y in 0..size[1] as usize {
                let start = y * stride as usize;
                stripped.extend_from_slice(&padded[start..start + row]);
            }
            stripped
        };
        if pixels.iter().all(|byte| *byte == 0) {
            return Err(
                "the captured frame is entirely black: the graphics driver returned an empty frame"
                    .to_string(),
            );
        }
        Ok((pixels, size))
    }

    pub fn image_revision(&self, slot: SlotId) -> u64 {
        self.slots.get(&slot).map_or(0, |slot| slot.revision)
    }

    pub fn info(&self, slot: SlotId) -> FrameInfo {
        self.slots
            .get(&slot)
            .map_or_else(FrameInfo::default, |slot| slot.info)
    }

    pub fn set_level_pin(&mut self, pin: Option<usize>) {
        self.pin = pin;
        self.renderer.set_level_pin(pin);
    }

    pub fn cadence(&self) -> grana_render::Cadence {
        self.renderer.cadence()
    }

    pub fn reset_cadence(&mut self) {
        self.renderer.reset_cadence();
    }

    pub fn failure(&self, slot: SlotId) -> Option<&str> {
        self.slots
            .get(&slot)
            .and_then(|slot| slot.failure.as_ref())
            .map(|failure| failure.detail.as_str())
    }

    pub fn request_pick(
        &mut self,
        device: &Device,
        queue: &Queue,
        slot: SlotId,
        point: [u32; 2],
    ) -> bool {
        let identities = {
            let Some(entry) = self.slots.get(&slot) else {
                return false;
            };
            if entry.pending_pick.is_some() {
                return false;
            }
            let Some(image) = entry.image.as_ref() else {
                return false;
            };
            if point[0] >= image.size[0] || point[1] >= image.size[1] {
                return false;
            }
            let Some(prepared) = entry.prepared.as_ref() else {
                return false;
            };
            Identities {
                picks: prepared.rendered.picks().to_vec(),
                labels: prepared.rendered.label_rows().to_vec(),
                members: prepared.rendered.members.clone(),
            }
        };
        if !self.renderer.request_pick(device, queue, slot, point) {
            return false;
        }
        self.slots
            .get_mut(&slot)
            .expect("the picked slot exists")
            .pending_pick = Some(identities);
        true
    }

    pub fn poll_pick(&mut self, device: &Device, slot: SlotId) -> Result<Option<Picked>, String> {
        let Some(entry) = self.slots.get(&slot) else {
            return Ok(None);
        };
        if entry.pending_pick.is_none() {
            return Ok(None);
        }
        let Some(pick) = self.renderer.poll_pick(device, slot)? else {
            return Ok(None);
        };
        let identities = self
            .slots
            .get_mut(&slot)
            .and_then(|slot| slot.pending_pick.take())
            .expect("the pick was pending");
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

    pub fn pick_pending(&self, slot: SlotId) -> bool {
        self.slots
            .get(&slot)
            .is_some_and(|slot| slot.pending_pick.is_some())
    }
}
