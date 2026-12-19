use std::sync::Arc;

use grana_display::{Camera, Shading};
use grana_volume::srgb_to_linear;

use grana_lod::{LodMesh, LodView};
use grana_render::{
    ChannelRow, Digest, Label, Labels, Layer, LayerKey, LayerShape, SceneFrame, Splat, SplatChunk,
    SplatLevel, Splats, Style, Versions, splat_bytes,
};
use grana_scene::{Item, ObjectFrame, ObjectSet, Scene, Selection, SelectionIndex};

use crate::splat::{SplatCache, SplatMembers};
use crate::spot::{self, Choice};
use crate::style::StyleCache;

const SEED_COLOR: [f32; 3] = [1.00, 0.97, 0.90];
const SEED_SCALE: f32 = 2.0;
const SEED_PART: u64 = 0;
const DETECTION_PART: u64 = 1;
const HIGHLIGHT_PART: u64 = 2;
pub(crate) const OBJECT_PART: u32 = 0;
pub(crate) const TRACK_PART: u32 = 1;
pub(crate) const OUTLINE_PART: u32 = 2;
const SELECTED_OUTLINE: [f32; 3] = [1.0, 0.86, 0.45];

#[derive(Clone, Copy)]
pub struct Lens<'a> {
    pub camera: &'a Camera,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Targets {
    splats: Vec<Choice>,
    lod: Option<LodView>,
}

pub struct Cache {
    splats: SplatCache,
    styles: StyleCache,
    labels: Vec<Option<LabelEntry>>,
    label_mix: Vec<(u64, u64, usize, u64)>,
    splat_mix: Vec<(u64, u64, usize, u64)>,
}

struct LabelEntry {
    key: u64,
    labels: Labels,
    ids: Arc<[(u32, Selection)]>,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

impl Cache {
    pub fn new() -> Self {
        Self {
            splats: SplatCache::new(),
            styles: StyleCache::new(),
            labels: Vec::new(),
            label_mix: Vec::new(),
            splat_mix: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.splats.clear();
        self.styles.clear();
        self.labels.clear();
        self.label_mix.clear();
        self.splat_mix.clear();
    }

    fn selection_mix(&mut self, scene: &Scene, index: &SelectionIndex, set: &ObjectSet) -> u64 {
        let epoch = scene.selections_epoch();
        let selected = index.in_set(set.id());
        let id = set.id().raw();
        if let Some((_, _, _, mix)) = self.label_mix.iter().find(|(held_id, held_epoch, len, _)| {
            *held_id == id && *held_epoch == epoch && *len == selected.len()
        }) {
            return *mix;
        }
        let mut digest = Digest::new();
        digest.mix(selected.len() as u64);
        for selection in selected {
            digest.mix(selection.set.raw());
            digest.mix(item_digest(selection.item));
        }
        let mix = digest.finish();
        self.label_mix
            .retain(|(_, held_epoch, _, _)| *held_epoch == epoch);
        self.label_mix.push((id, epoch, selected.len(), mix));
        mix
    }

    fn splat_selection_mix(
        &mut self,
        scene: &Scene,
        index: &SelectionIndex,
        set: &ObjectSet,
    ) -> u64 {
        let epoch = scene.selections_epoch();
        let selected = index.in_set(set.id());
        let id = set.id().raw();
        if let Some((_, _, _, mix)) = self.splat_mix.iter().find(|(held_id, held_epoch, len, _)| {
            *held_id == id && *held_epoch == epoch && *len == selected.len()
        }) {
            return *mix;
        }
        let mix = crate::splat::selection_digest(index, set);
        self.splat_mix
            .retain(|(_, held_epoch, _, _)| *held_epoch == epoch);
        self.splat_mix.push((id, epoch, selected.len(), mix));
        mix
    }
}

#[derive(Clone)]
pub(crate) struct PickRows {
    base: u32,
    ids: Arc<[Selection]>,
}

impl PickRows {
    pub(crate) fn resolve(&self, index: u32) -> Option<Selection> {
        let offset = index.checked_sub(self.base)?;
        self.ids.get(offset as usize).copied()
    }
}

#[derive(Clone)]
pub(crate) struct LabelRows {
    channel: u32,
    ids: Arc<[(u32, Selection)]>,
}

impl LabelRows {
    pub(crate) fn resolve(&self, channel: u32, label: u32) -> Option<Selection> {
        if self.channel != channel {
            return None;
        }
        self.ids
            .binary_search_by_key(&label, |(held, _)| *held)
            .ok()
            .map(|index| self.ids[index].1)
    }
}

pub struct RenderedScene {
    pub versions: Versions,
    pub channels: Vec<ChannelRow>,
    pub layers: Vec<Layer>,
    pub splats: Vec<SplatChunk>,
    pub(crate) members: Vec<SplatMembers>,
    shading: Shading,
    picks: Vec<PickRows>,
    labels: Vec<LabelRows>,
}

impl RenderedScene {
    pub fn frame<'a>(&'a self, overlays: &'a [grana_render::Overlay<'a>]) -> SceneFrame<'a> {
        SceneFrame::new(
            self.versions,
            &self.channels,
            self.shading,
            &self.layers,
            Splats::new(&self.splats),
            overlays,
        )
    }

    pub fn splat_count(&self) -> usize {
        self.splats
            .iter()
            .filter(|chunk| chunk.active())
            .map(SplatChunk::len)
            .sum()
    }

    pub fn style(&self, index: u32) -> Option<Selection> {
        self.picks.iter().find_map(|rows| rows.resolve(index))
    }

    pub(crate) fn picks(&self) -> &[PickRows] {
        &self.picks
    }

    pub fn label(&self, channel: u32, label: u32) -> Option<Selection> {
        self.labels
            .iter()
            .find_map(|rows| rows.resolve(channel, label))
    }

    pub(crate) fn label_rows(&self) -> &[LabelRows] {
        &self.labels
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    topology: u64,
    classification: u64,
    appearance: u64,
    display: u64,
}

impl Key {
    pub(crate) fn from_parts(
        topology: u64,
        classification: u64,
        appearance: u64,
        display: u64,
    ) -> Self {
        Self {
            topology,
            classification,
            appearance,
            display,
        }
    }

    pub fn topology(self) -> u64 {
        self.topology
    }

    pub fn classification(self) -> u64 {
        self.classification
    }

    pub fn appearance(self) -> u64 {
        self.appearance
    }

    pub fn display(self) -> u64 {
        self.display
    }

    pub fn digest(self) -> u64 {
        let mut digest = Digest::new();
        digest.mix(self.topology);
        digest.mix(self.classification);
        digest.mix(self.appearance);
        digest.mix(self.display);
        digest.finish()
    }
}

fn item_digest(item: Item) -> u64 {
    match item {
        Item::Object(id) => u64::from(id.raw()) * 2,
        Item::Track(id) => u64::from(id.raw()) * 2 + 1,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SetFingerprint {
    revision: u64,
    shape: u64,
    document: u64,
    opacity: u32,
    shown: bool,
    track_visible: bool,
    frame_stamp: u64,
    frame_appearance: u64,
    tracks: u64,
    lod: Option<u64>,
    projected: u64,
    table: u64,
}

fn lod_stamp(scene: &Scene, set: &ObjectSet) -> Option<u64> {
    if !scene.shown(set) {
        return None;
    }
    let handle = set.frame_handle(scene.time());
    match handle.as_ref().and_then(|frame| frame.resident_frame()) {
        Some(ObjectFrame::Surfaces(surfaces)) => Some(surfaces.lod_revision()),
        Some(ObjectFrame::Cells(cells)) => Some(cells.lod_revision()),
        _ => None,
    }
}

pub(crate) fn set_fingerprint(scene: &Scene, set: &ObjectSet) -> SetFingerprint {
    let time = scene.time();
    let projected = match set.localization() {
        Some(source) if source.projected() => source
            .projected_frames(time, scene.frame_count())
            .iter()
            .fold(0u64, |held, &frame| {
                held.wrapping_add(
                    set.frame_stamp(frame)
                        .map_or(u64::MAX, |stamp| stamp.raw())
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15),
                )
                .rotate_left(29)
            }),
        _ => 0,
    };
    SetFingerprint {
        revision: set.revision().raw(),
        shape: set.shape().raw(),
        document: set.document().raw(),
        opacity: set.opacity().to_bits(),
        shown: scene.shown(set),
        track_visible: set.track_visible(),
        frame_stamp: set.frame_stamp(time).map_or(u64::MAX, |stamp| stamp.raw()),
        frame_appearance: set
            .frame_appearance(time)
            .map_or(u64::MAX, |stamp| stamp.raw()),
        tracks: set
            .tracks()
            .map_or(u64::MAX, |tracks| tracks.revision().raw()),
        lod: lod_stamp(scene, set),
        projected,
        table: scene.table_revision(set.id()).unwrap_or(u64::MAX),
    }
}

pub(crate) fn set_partials(scene: &Scene, set: &ObjectSet) -> (u64, u64, u64) {
    let mut topology = Digest::new();
    topology.mix(set.id().raw());
    topology.mix(set.revision().raw());
    topology.mix(
        set.frame_stamp(scene.time())
            .map_or(u64::MAX, |stamp| stamp.raw()),
    );
    if let Some(lod) = lod_stamp(scene, set) {
        topology.mix(lod);
    }
    if let Some(source) = set.localization()
        && source.projected()
    {
        for time in source.projected_frames(scene.time(), scene.frame_count()) {
            topology.mix(set.frame_stamp(time).map_or(u64::MAX, |stamp| stamp.raw()));
        }
    }
    topology.mix(
        set.tracks()
            .map_or(u64::MAX, |tracks| tracks.revision().raw()),
    );
    let mut classification = Digest::new();
    classification.mix(set.shape().raw());
    classification.flag(scene.shown(set));
    classification.mix(u64::from(set.opacity().to_bits()));
    classification.flag(set.track_visible());
    classification.mix(
        set.frame_appearance(scene.time())
            .map_or(u64::MAX, |stamp| stamp.raw()),
    );
    let mut appearance = Digest::new();
    appearance.mix(set.document().raw());
    appearance.mix(scene.table_revision(set.id()).unwrap_or(u64::MAX));
    (
        topology.finish(),
        classification.finish(),
        appearance.finish(),
    )
}

struct KeyEntry {
    id: u64,
    fingerprint: SetFingerprint,
    topology: u64,
    classification: u64,
    appearance: u64,
}

pub struct KeyCache {
    entries: Vec<KeyEntry>,
    selections: Option<(u64, usize, u64)>,
}

impl Default for KeyCache {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyCache {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            selections: None,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.selections = None;
    }

    pub fn key(&mut self, scene: &Scene) -> Key {
        let mut topology = Digest::new();
        topology.mix(u64::from(scene.time()));
        topology.mix(scene.channels.len() as u64);
        topology.mix(scene.derived().len() as u64);
        let mut classification = Digest::new();
        let mut appearance = Digest::new();
        let mut count = 0usize;
        for set in scene.objects.iter() {
            let fingerprint = set_fingerprint(scene, set);
            let id = set.id().raw();
            let held = self
                .entries
                .get(count)
                .is_some_and(|entry| entry.id == id && entry.fingerprint == fingerprint);
            if !held {
                let (topology_part, classification_part, appearance_part) =
                    set_partials(scene, set);
                let entry = KeyEntry {
                    id,
                    fingerprint,
                    topology: topology_part,
                    classification: classification_part,
                    appearance: appearance_part,
                };
                match self.entries.get_mut(count) {
                    Some(slot) => *slot = entry,
                    None => self.entries.push(entry),
                }
            }
            let entry = &self.entries[count];
            topology.mix(entry.topology);
            classification.mix(entry.classification);
            appearance.mix(entry.appearance);
            count += 1;
        }
        self.entries.truncate(count);
        appearance.mix(self.selections_digest(scene));
        Key::from_parts(
            topology.finish(),
            classification.finish(),
            appearance.finish(),
            display_digest(scene),
        )
    }

    fn selections_digest(&mut self, scene: &Scene) -> u64 {
        let epoch = scene.selections_epoch();
        let len = scene.selections().len();
        if let Some((held_epoch, held_len, digest)) = self.selections
            && held_epoch == epoch
            && held_len == len
        {
            return digest;
        }
        let digest = selections_digest(scene);
        self.selections = Some((epoch, len, digest));
        digest
    }
}

pub(crate) fn selections_digest(scene: &Scene) -> u64 {
    let mut appearance = Digest::new();
    for selection in scene.selections() {
        appearance.mix(selection.set.raw());
        appearance.mix(item_digest(selection.item));
    }
    appearance.finish()
}

pub(crate) fn display_digest(scene: &Scene) -> u64 {
    let mut display = Digest::new();
    for channel in &scene.channels {
        display.flag(channel.enabled);
        display.real(channel.opacity);
        display.real(channel.gamma);
        display.flag(channel.equalized);
        display.mix(channel.projection().index() as u64);
        display.real(channel.window.min());
        display.real(channel.window.max());
        display.mix(channel.transfer_digest());
    }
    display.real(scene.shading.ambient);
    display.real(scene.shading.diffuse);
    display.real(scene.shading.shadows);
    display.real(scene.shading.azimuth);
    display.real(scene.shading.elevation);
    display.finish()
}

pub struct SceneCache {
    targets: Option<TargetCache>,
    rendered: Option<RenderedCache>,
}

struct TargetCache {
    topology: u64,
    classification: u64,
    targets: Arc<Targets>,
}

struct RenderedCache {
    key: Key,
    targets: Arc<Targets>,
    rendered: RenderedScene,
}

impl Default for SceneCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneCache {
    pub fn new() -> Self {
        Self {
            targets: None,
            rendered: None,
        }
    }

    pub fn clear(&mut self) {
        self.targets = None;
        self.rendered = None;
    }

    pub fn retained(&self, key: Key) -> bool {
        self.rendered.as_ref().is_some_and(|held| held.key == key)
    }

    pub fn rendered(&self) -> Option<&RenderedScene> {
        self.rendered.as_ref().map(|held| &held.rendered)
    }

    pub fn prepare(
        &mut self,
        key: Key,
        scene: &Scene,
        lens: Option<Lens<'_>>,
        cache: &mut Cache,
        budget: u64,
    ) -> Result<&RenderedScene, String> {
        let targets = plan_with(scene, lens, cache)?;
        let targets = match &self.targets {
            Some(held)
                if held.topology == key.topology()
                    && held.classification == key.classification()
                    && held.targets.as_ref() == &targets =>
            {
                Arc::clone(&held.targets)
            }
            _ => {
                let held = Arc::new(targets);
                self.targets = Some(TargetCache {
                    topology: key.topology(),
                    classification: key.classification(),
                    targets: Arc::clone(&held),
                });
                held
            }
        };
        let stale = self
            .rendered
            .as_ref()
            .is_none_or(|held| held.key != key || held.targets.as_ref() != targets.as_ref());
        if stale {
            let rendered = frame(scene, &targets, cache, budget)?;
            self.rendered = Some(RenderedCache {
                key,
                targets,
                rendered,
            });
        }
        let held = self.rendered.as_ref().expect("the rendered scene is ready");
        Ok(&held.rendered)
    }
}

pub fn plan(scene: &Scene, lens: Option<Lens<'_>>) -> Result<Targets, String> {
    plan_with(scene, lens, &mut Cache::new())
}

pub fn plan_with(
    scene: &Scene,
    lens: Option<Lens<'_>>,
    cache: &mut Cache,
) -> Result<Targets, String> {
    let mut choices = Vec::new();
    for set in scene.objects.iter() {
        if !scene.shown(set) {
            continue;
        }
        choices.push(match lens {
            Some(lens) => {
                let pixels = lens
                    .camera
                    .world_per_point(lens.height as f32, lens.camera.distance());
                cache.splats.choose(scene, set, pixels)?
            }
            None => Choice::Full,
        });
    }
    let lod = lens.map(|lens| {
        LodView::snap(
            lens.camera.eye().to_array(),
            lens.camera.pixels_per_world(lens.height),
            lens.camera.projection().orthographic(),
            lens.camera.distance(),
        )
    });
    Ok(Targets {
        splats: choices,
        lod,
    })
}

pub fn frame(
    scene: &Scene,
    targets: &Targets,
    cache: &mut Cache,
    budget: u64,
) -> Result<RenderedScene, String> {
    let mut available = budget;
    let mut layers = Vec::new();
    let mut picks = Vec::new();
    let mut splats = Vec::new();
    let mut members = Vec::new();
    let mut topology = Digest::new();
    let mut classification = Digest::new();
    let mut appearance = Digest::new();
    let mut splat_versions = Digest::new();
    let mut ordinal = 0usize;
    let mut base = 0u32;
    let time = scene.time();
    let selection_index = scene.selection_index();
    let seed_radius = SEED_SCALE * scene.dataset.voxel_size().min_element();
    topology.mix(scene.channels.len() as u64);
    topology.mix(scene.dataset.channels().len() as u64);
    for set in scene.objects.iter() {
        let shown = scene.shown(set);
        topology.mix(set.id().raw());
        classification.mix(set.shape().raw());
        classification.flag(shown);
        classification.mix(u64::from(set.opacity().to_bits()));
        classification.flag(set.track_visible());
        classification.mix(
            set.frame_appearance(time)
                .map_or(u64::MAX, |stamp| stamp.raw()),
        );
        appearance.mix(set.document().raw());
        appearance.mix(scene.table_revision(set.id()).unwrap_or(u64::MAX));
        if !shown {
            continue;
        }
        let choice = targets.splats[ordinal];
        ordinal += 1;
        let seeds = scene.seeds(set.id());
        if !seeds.is_empty() {
            spend(&mut available, splat_bytes(seeds.len() as u64), "seed")?;
            let seed_sigma = seed_radius / grana_object::RADIUS_PER_SIGMA;
            let seed_color = srgb_to_linear(SEED_COLOR);
            let mut seeded = Vec::with_capacity(seeds.len());
            for seed in seeds {
                seeded.push(Splat::gaussian(*seed, [seed_sigma; 3], seed_color, 1.0));
            }
            let key = splat_key(set.id().raw(), SEED_PART);
            let stamp = seed_stamp(scene, set);
            let count = seeded.len();
            splat_versions.mix(key);
            splat_versions.mix(stamp);
            let chunk = SplatChunk::single(key, stamp, seeded);
            splats.push(chunk);
            members.push(SplatMembers::standalone(key, set.id(), count));
        }
        let frame = match set.frame_shared(time) {
            Ok(Some(frame)) => frame,
            Ok(None) => continue,
            Err(error) => return Err(error.to_string()),
        };

        if frame.spots().is_some() {
            let prepared = cache.splats.prepare(
                scene,
                set,
                splat_key(set.id().raw(), DETECTION_PART),
                choice,
                available,
            )?;
            spend(&mut available, prepared.used, "detection")?;
            for chunk in &prepared.chunks {
                splat_versions.mix(chunk.key());
                splat_versions.mix(u64::from(chunk.level()));
                splat_versions.flag(chunk.active());
                splat_versions.mix(chunk.data().geometry_stamp());
                splat_versions.mix(chunk.data().style_stamp());
            }
            splats.extend(prepared.chunks);
            members.push(prepared.members);
            let spots = frame.spots().expect("the frame carries spots");
            let selected = selection_index
                .in_set(set.id())
                .iter()
                .filter_map(|held| match held.item {
                    Item::Object(id) => Some(id),
                    Item::Track(_) => None,
                })
                .collect::<Vec<_>>();
            let mut flags = std::collections::HashMap::new();
            for id in &selected {
                if let Some(index) = spots.index_of(*id) {
                    flags.insert(
                        index,
                        set.visible_object(time, index)
                            .map_err(|error| error.to_string())?,
                    );
                }
            }
            let visible = |index: usize| flags.get(&index).copied().unwrap_or(false);
            let highlight = spot::highlights(spots, &selected, set.opacity(), visible);
            if !highlight.geometry.is_empty() {
                let key = splat_key(set.id().raw(), HIGHLIGHT_PART);
                let mix = cache.splat_selection_mix(scene, &selection_index, set);
                let stamp = highlight_stamp(scene, set, mix);
                splat_versions.mix(key);
                splat_versions.mix(stamp);
                let chunk = SplatChunk::new(
                    key,
                    0,
                    true,
                    SplatLevel::new(
                        stamp,
                        stamp,
                        Arc::new(highlight.geometry),
                        Arc::new(highlight.style),
                    ),
                );
                spend(&mut available, chunk.bytes(), "highlight")?;
                splats.push(chunk);
                members.push(SplatMembers::new(key, set.id(), highlight.members));
            }
        }
        let traced = set.provenance().is_traced();
        let geometry = match frame.as_ref() {
            ObjectFrame::Surfaces(_) if traced => None,
            ObjectFrame::Surfaces(surfaces) => surfaces
                .adaptive_mesh(targets.lod)
                .map(Some)
                .map_err(|error| error.to_string())?,
            ObjectFrame::Cells(cells) => cells
                .adaptive_mesh(targets.lod)
                .map(Some)
                .map_err(|error| error.to_string())?,
            ObjectFrame::Spots(_) | ObjectFrame::Filaments(_) | ObjectFrame::Spines(_) => frame
                .geometry()
                .map_err(|error| error.to_string())?
                .map(LodMesh::base),
        };
        if let (Some(mesh), Some(stamp), Some(geometry_id), Some(look_id)) = (
            geometry,
            set.frame_stamp(time),
            set.frame_geometry(time),
            set.frame_appearance(time),
        ) && !mesh.mesh().is_empty()
        {
            let lod_key = mesh.key();
            let mesh = Arc::clone(mesh.mesh());
            let count = frame.object_count();
            let rows = cache.styles.rows(
                scene,
                &selection_index,
                set,
                OBJECT_PART,
                count,
                |styles, ids| {
                    let colors = scene
                        .object_colors(set)
                        .map_err(|error| error.to_string())?;
                    for object in 0..count {
                        let visible = set
                            .visible_object(time, object)
                            .map_err(|error| error.to_string())?;
                        let color = colors
                            .as_ref()
                            .and_then(|colors| colors.get(object).copied())
                            .unwrap_or_else(|| set.color());
                        let selected = frame.id_of(object).is_some_and(|id| {
                            selection_index.contains(&Selection {
                                set: set.id(),
                                item: Item::Object(id),
                            })
                        });
                        styles.push(
                            Style::new(color, visible, selected, set.opacity())
                                .with_material(set.material()),
                        );
                        if let Some(id) = frame.id_of(object) {
                            ids.push(Selection {
                                set: set.id(),
                                item: Item::Object(id),
                            });
                        }
                    }
                    Ok(())
                },
            )?;
            appearance.mix(rows.digest());
            classification.mix(rows.classification());
            let mut geometry = Digest::new();
            geometry.mix(geometry_id.raw());
            geometry.mix(lod_key);
            let polygon = frame
                .spots()
                .is_some_and(|spots| spots.polygons().iter().any(Option::is_some));
            let shape = if polygon {
                LayerShape::PolygonFill
            } else {
                LayerShape::Mesh
            };
            let layer = Layer::new(
                LayerKey::new(set.id().raw(), OBJECT_PART, 0),
                geometry.finish(),
                look_id.raw(),
                mesh,
                rows.styles(),
                base,
            )
            .with_shape(shape);
            topology.mix(layer.key().digest());
            topology.mix(geometry_id.raw());
            topology.mix(stamp.raw());
            topology.mix(count as u64);
            topology.mix(u64::from(base));
            appearance.mix(layer.look());
            base += count as u32;
            picks.push(PickRows {
                base: layer.pick_base(),
                ids: rows.ids(),
            });
            layers.push(layer);
        }
        if let ObjectFrame::Spots(spots) = frame.as_ref()
            && let Some(outline) = spots.polygon_outline_mesh()
            && let (Some(stamp), Some(geometry_id), Some(look_id)) = (
                set.frame_stamp(time),
                set.frame_geometry(time),
                set.frame_appearance(time),
            )
            && !outline.is_empty()
        {
            let count = frame.object_count();
            let rows = cache.styles.rows(
                scene,
                &selection_index,
                set,
                OUTLINE_PART,
                count,
                |styles, ids| {
                    for object in 0..count {
                        let visible = set
                            .visible_object(time, object)
                            .map_err(|error| error.to_string())?;
                        let selected = frame.id_of(object).is_some_and(|id| {
                            selection_index.contains(&Selection {
                                set: set.id(),
                                item: Item::Object(id),
                            })
                        });
                        let color = if selected {
                            SELECTED_OUTLINE
                        } else {
                            let base = set.color();
                            [0, 1, 2].map(|axis| base[axis] + (1.0 - base[axis]) * 0.22)
                        };
                        styles.push(
                            Style::new(color, visible, selected, set.opacity())
                                .with_material(set.material()),
                        );
                        if let Some(id) = frame.id_of(object) {
                            ids.push(Selection {
                                set: set.id(),
                                item: Item::Object(id),
                            });
                        }
                    }
                    Ok(())
                },
            )?;
            appearance.mix(rows.digest());
            classification.mix(rows.classification());
            let mut geometry = Digest::new();
            geometry.mix(geometry_id.raw());
            geometry.mix(OUTLINE_PART as u64);
            let layer = Layer::new(
                LayerKey::new(set.id().raw(), OUTLINE_PART, 0),
                geometry.finish(),
                look_id.raw(),
                outline,
                rows.styles(),
                base,
            )
            .with_shape(LayerShape::PolygonOutline);
            topology.mix(layer.key().digest());
            topology.mix(geometry_id.raw());
            topology.mix(stamp.raw());
            topology.mix(count as u64);
            topology.mix(u64::from(base));
            appearance.mix(layer.look());
            base += count as u32;
            picks.push(PickRows {
                base: layer.pick_base(),
                ids: rows.ids(),
            });
            layers.push(layer);
        }
        if let Some(tracks) = set.tracks()
            && !tracks.set().is_empty()
        {
            let visible = set.track_visible();
            let count = tracks.set().len();
            let colors = scene.track_colors(set).map_err(|error| error.to_string())?;
            let rows = cache.styles.rows(
                scene,
                &selection_index,
                set,
                TRACK_PART,
                count,
                |styles, ids| {
                    for (index, track) in tracks.set().tracks().iter().enumerate() {
                        let shown = visible && set.visible_track(track.id());
                        let color = colors
                            .as_ref()
                            .and_then(|colors| colors.get(index).copied())
                            .unwrap_or_else(|| set.color());
                        styles.push(
                            Style::new(
                                color,
                                shown,
                                selection_index.contains(&Selection {
                                    set: set.id(),
                                    item: Item::Track(track.id()),
                                }),
                                set.opacity(),
                            )
                            .with_material(set.material()),
                        );
                        ids.push(Selection {
                            set: set.id(),
                            item: Item::Track(track.id()),
                        });
                    }
                    Ok(())
                },
            )?;
            appearance.mix(rows.digest());
            classification.mix(rows.classification());
            let layer = Layer::new(
                LayerKey::new(set.id().raw(), TRACK_PART, 0),
                tracks.revision().raw(),
                tracks.revision().raw(),
                tracks.mesh(),
                rows.styles(),
                base,
            );
            topology.mix(layer.key().digest());
            topology.mix(layer.geometry());
            topology.mix(count as u64);
            topology.mix(u64::from(base));
            base += count as u32;
            picks.push(PickRows {
                base: layer.pick_base(),
                ids: rows.ids(),
            });
            layers.push(layer);
        }
    }
    for selection in scene.selections() {
        appearance.mix(selection.set.raw());
        appearance.mix(item_digest(selection.item));
    }
    assert_eq!(
        ordinal,
        targets.splats.len(),
        "the targets cover every shown set"
    );
    assert_eq!(layers.len(), picks.len(), "every layer names its pick rows");
    let present = scene.objects.iter().map(|set| set.id()).collect::<Vec<_>>();
    cache.splats.retain(&present);
    cache.styles.retain(&present);
    let (tables, label_picks) = label_tables(scene, &selection_index, cache)?;
    Ok(RenderedScene {
        versions: Versions::new(
            topology.finish(),
            classification.finish(),
            appearance.finish(),
            splat_versions.finish(),
        ),
        channels: channel_rows(scene, tables),
        layers,
        splats,
        members,
        shading: scene.shading,
        picks,
        labels: label_picks,
    })
}

fn channel_rows(scene: &Scene, labels: Vec<Option<Labels>>) -> Vec<ChannelRow> {
    let mut labels = labels.into_iter();
    scene
        .channels
        .iter()
        .enumerate()
        .map(|(index, channel)| {
            ChannelRow::new(grana_render::ChannelRowParts {
                visible: channel.enabled,
                opacity: channel.opacity,
                projection: channel.projection(),
                intensity: channel.window,
                gamma: channel.gamma,
                equalized: channel.equalized,
                histogram: scene.dataset.channels()[index].histogram_shared(),
                transfer: channel.transfer().clone(),
                transfer_digest: channel.transfer_digest(),
                labels: labels.next().flatten(),
            })
        })
        .collect()
}

fn label_tables(
    scene: &Scene,
    index: &SelectionIndex,
    cache: &mut Cache,
) -> Result<(Vec<Option<Labels>>, Vec<LabelRows>), String> {
    let mut tables = (0..scene.channels.len()).map(|_| None).collect::<Vec<_>>();
    cache.labels.resize_with(scene.channels.len(), || None);
    let mut rows = Vec::new();
    for (channel, table) in tables.iter_mut().enumerate() {
        let Some(set) = scene
            .traced_object(channel)
            .and_then(|id| scene.objects.get(id))
        else {
            continue;
        };
        let key = label_key(scene, index, set, cache);
        let held = cache.labels[channel]
            .as_ref()
            .filter(|entry| entry.key == key)
            .map(|entry| (entry.labels.clone(), Arc::clone(&entry.ids)));
        let (labels, ids) = match held {
            Some((labels, ids)) => (labels, ids),
            None => {
                let (labels, picks) = label_table(scene, index, set)?;
                cache.labels[channel] = Some(LabelEntry {
                    key,
                    labels: labels.clone(),
                    ids: Arc::clone(&picks.ids),
                });
                (labels, picks.ids)
            }
        };
        *table = Some(labels);
        rows.push(LabelRows {
            channel: channel as u32,
            ids,
        });
    }
    Ok((tables, rows))
}

fn label_key(scene: &Scene, index: &SelectionIndex, set: &ObjectSet, cache: &mut Cache) -> u64 {
    let time = scene.time();
    let mut digest = Digest::new();
    digest.mix(set.id().raw());
    digest.mix(u64::from(time));
    digest.mix(set.document().raw());
    digest.mix(set.frame_stamp(time).map_or(u64::MAX, |stamp| stamp.raw()));
    digest.mix(
        set.frame_appearance(time)
            .map_or(u64::MAX, |stamp| stamp.raw()),
    );
    digest.mix(u64::from(set.opacity().to_bits()));
    digest.flag(scene.channels[set.channel()].enabled);
    digest.mix(u64::from(label_span(scene.channel(set.channel()))));
    digest.mix(cache.selection_mix(scene, index, set));
    digest.finish()
}

fn label_table(
    scene: &Scene,
    index: &SelectionIndex,
    set: &ObjectSet,
) -> Result<(Labels, LabelRows), String> {
    let span = label_span(scene.channel(set.channel()));
    let default = Label::new(1.0, false);
    let mut overrides = Vec::new();
    let mut ids = Vec::new();
    if scene.channels[set.channel()].enabled {
        let time = scene.time();
        let opacity = set.opacity();
        let frame = set.frame_handle(time);
        let ids_of = frame.as_ref().map(|frame| frame.ids());
        for (object, id) in ids_of
            .as_ref()
            .map(|ids| ids.as_slice())
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let label = id.raw();
            if label == 0 {
                continue;
            }
            let visible = set
                .visible_object(time, object)
                .map_err(|error| error.to_string())?;
            let row = Label::new(
                match visible {
                    true => opacity,
                    false => 0.0,
                },
                index.contains(&Selection {
                    set: set.id(),
                    item: Item::Object(*id),
                }),
            );
            if row != default {
                overrides.push((label, row));
            }
            ids.push((
                label,
                Selection {
                    set: set.id(),
                    item: Item::Object(*id),
                },
            ));
        }
    }
    ids.sort_unstable_by_key(|(label, _)| *label);
    for pair in ids.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "an object frame names each label at most once"
        );
    }
    Ok((
        Labels::sparse(span, overrides),
        LabelRows {
            channel: set.channel() as u32,
            ids: ids.into(),
        },
    ))
}

fn label_span(channel: &grana_volume::ChannelInfo) -> u32 {
    grana_render::label_span(channel).max(2)
}

fn seed_stamp(scene: &Scene, set: &ObjectSet) -> u64 {
    let mut stamp = Digest::new();
    stamp.mix(set.id().raw());
    stamp.mix(u64::from(scene.time()));
    for seed in scene.seeds(set.id()) {
        for axis in seed {
            stamp.real(*axis);
        }
    }
    stamp.finish()
}

fn highlight_stamp(scene: &Scene, set: &ObjectSet, selection_mix: u64) -> u64 {
    let mut stamp = Digest::new();
    stamp.mix(set.id().raw());
    stamp.mix(
        set.frame_stamp(scene.time())
            .map_or(u64::MAX, |held| held.raw()),
    );
    stamp.mix(u64::from(scene.time()));
    stamp.mix(set.document().raw());
    stamp.mix(u64::from(set.opacity().to_bits()));
    stamp.mix(selection_mix);
    stamp.finish()
}

fn splat_key(set: u64, part: u64) -> u64 {
    let mut key = Digest::new();
    key.mix(set);
    key.mix(part);
    key.finish()
}

fn spend(available: &mut u64, bytes: u64, part: &str) -> Result<(), String> {
    *available = available.checked_sub(bytes).ok_or_else(|| {
        format!("the {part} splats hold {bytes} bytes but the splat residency keeps {available}")
    })?;
    Ok(())
}
