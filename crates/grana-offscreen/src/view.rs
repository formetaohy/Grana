use std::sync::Arc;

use grana_core::srgb_to_linear;
use grana_display::{Camera, Shading};

use grana_geometry::lod::{LodMesh, LodView};
use grana_render::{
    ChannelRow, Digest, Label, Labels, Layer, LayerKey, LayerShape, SceneFrame, Splat, SplatChunk,
    Splats, Style, Versions, splat_bytes,
};
use grana_scene::{ObjectFrame, ObjectSet, Scene};

use crate::splat::SplatCache;
use crate::spot::Choice;
use crate::style::StyleCache;

const SEED_COLOR: [f32; 3] = [1.00, 0.97, 0.90];
const SEED_SCALE: f32 = 2.0;
const SEED_PART: u64 = 0;
const DETECTION_PART: u64 = 1;
pub(crate) const OBJECT_PART: u32 = 0;
pub(crate) const TRACK_PART: u32 = 1;
pub(crate) const OUTLINE_PART: u32 = 2;

#[derive(Clone, Copy)]
pub(crate) struct Lens<'a> {
    pub camera: &'a Camera,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Targets {
    splats: Vec<Choice>,
    lod: Option<LodView>,
}

pub(crate) struct Cache {
    splats: SplatCache,
    styles: StyleCache,
    labels: Vec<Option<LabelEntry>>,
}

struct LabelEntry {
    key: u64,
    labels: Labels,
}

impl Default for Cache {
    fn default() -> Self {
        Self::new()
    }
}

impl Cache {
    pub(crate) fn new() -> Self {
        Self {
            splats: SplatCache::new(),
            styles: StyleCache::new(),
            labels: Vec::new(),
        }
    }
}

pub(crate) struct RenderedScene {
    pub(crate) versions: Versions,
    pub(crate) channels: Vec<ChannelRow>,
    pub(crate) layers: Vec<Layer>,
    pub(crate) splats: Vec<SplatChunk>,
    shading: Shading,
}

impl RenderedScene {
    pub(crate) fn frame<'a>(&'a self, overlays: &'a [grana_render::Overlay<'a>]) -> SceneFrame<'a> {
        SceneFrame::new(
            self.versions,
            &self.channels,
            self.shading,
            &self.layers,
            Splats::new(&self.splats),
            overlays,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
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

    pub(crate) fn topology(self) -> u64 {
        self.topology
    }

    pub(crate) fn classification(self) -> u64 {
        self.classification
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

pub(crate) struct KeyCache {
    entries: Vec<KeyEntry>,
}

impl Default for KeyCache {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyCache {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(crate) fn key(&mut self, scene: &Scene) -> Key {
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
        Key::from_parts(
            topology.finish(),
            classification.finish(),
            appearance.finish(),
            display_digest(scene),
        )
    }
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

pub(crate) struct SceneCache {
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
    pub(crate) fn new() -> Self {
        Self {
            targets: None,
            rendered: None,
        }
    }

    pub(crate) fn rendered(&self) -> Option<&RenderedScene> {
        self.rendered.as_ref().map(|held| &held.rendered)
    }

    pub(crate) fn prepare(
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

fn plan_with(scene: &Scene, lens: Option<Lens<'_>>, cache: &mut Cache) -> Result<Targets, String> {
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

fn frame(
    scene: &Scene,
    targets: &Targets,
    cache: &mut Cache,
    budget: u64,
) -> Result<RenderedScene, String> {
    let mut available = budget;
    let mut layers = Vec::new();
    let mut splats = Vec::new();
    let mut topology = Digest::new();
    let mut classification = Digest::new();
    let mut appearance = Digest::new();
    let mut splat_versions = Digest::new();
    let mut ordinal = 0usize;
    let mut base = 0u32;
    let time = scene.time();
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
            splat_versions.mix(key);
            splat_versions.mix(stamp);
            let chunk = SplatChunk::single(key, stamp, seeded);
            splats.push(chunk);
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
            let rows = cache
                .styles
                .rows(scene, set, OBJECT_PART, count, |styles| {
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
                        styles.push(
                            Style::new(color, visible, set.opacity()).with_material(set.material()),
                        );
                    }
                    Ok(())
                })?;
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
            let rows = cache
                .styles
                .rows(scene, set, OUTLINE_PART, count, |styles| {
                    for object in 0..count {
                        let visible = set
                            .visible_object(time, object)
                            .map_err(|error| error.to_string())?;
                        let base = set.color();
                        let color = [0, 1, 2].map(|axis| base[axis] + (1.0 - base[axis]) * 0.22);
                        styles.push(
                            Style::new(color, visible, set.opacity()).with_material(set.material()),
                        );
                    }
                    Ok(())
                })?;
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
            layers.push(layer);
        }
        if let Some(tracks) = set.tracks()
            && !tracks.set().is_empty()
        {
            let visible = set.track_visible();
            let count = tracks.set().len();
            let colors = scene.track_colors(set).map_err(|error| error.to_string())?;
            let rows = cache.styles.rows(scene, set, TRACK_PART, count, |styles| {
                for (index, track) in tracks.set().tracks().iter().enumerate() {
                    let shown = visible && set.visible_track(track.id());
                    let color = colors
                        .as_ref()
                        .and_then(|colors| colors.get(index).copied())
                        .unwrap_or_else(|| set.color());
                    styles.push(
                        Style::new(color, shown, set.opacity()).with_material(set.material()),
                    );
                }
                Ok(())
            })?;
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
            layers.push(layer);
        }
    }
    assert_eq!(
        ordinal,
        targets.splats.len(),
        "the targets cover every shown set"
    );
    let present = scene.objects.iter().map(|set| set.id()).collect::<Vec<_>>();
    cache.splats.retain(&present);
    cache.styles.retain(&present);
    let tables = label_tables(scene, cache)?;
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
        shading: scene.shading,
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

fn label_tables(scene: &Scene, cache: &mut Cache) -> Result<Vec<Option<Labels>>, String> {
    let mut tables = (0..scene.channels.len()).map(|_| None).collect::<Vec<_>>();
    cache.labels.resize_with(scene.channels.len(), || None);
    for (channel, table) in tables.iter_mut().enumerate() {
        let Some(set) = scene
            .traced_object(channel)
            .and_then(|id| scene.objects.get(id))
        else {
            continue;
        };
        let key = label_key(scene, set);
        let labels = match cache.labels[channel]
            .as_ref()
            .filter(|entry| entry.key == key)
            .map(|entry| entry.labels.clone())
        {
            Some(labels) => labels,
            None => {
                let labels = label_table(scene, set)?;
                cache.labels[channel] = Some(LabelEntry {
                    key,
                    labels: labels.clone(),
                });
                labels
            }
        };
        *table = Some(labels);
    }
    Ok(tables)
}

fn label_key(scene: &Scene, set: &ObjectSet) -> u64 {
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
    digest.finish()
}

fn label_table(scene: &Scene, set: &ObjectSet) -> Result<Labels, String> {
    let span = label_span(scene.channel(set.channel()));
    let default = Label::new(1.0);
    let mut overrides = Vec::new();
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
            let row = Label::new(match visible {
                true => opacity,
                false => 0.0,
            });
            if row != default {
                overrides.push((label, row));
            }
        }
    }
    Ok(Labels::sparse(span, overrides))
}

fn label_span(channel: &grana_core::ChannelInfo) -> u32 {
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
