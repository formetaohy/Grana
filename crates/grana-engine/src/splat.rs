use std::sync::Arc;

use grana_object::{SpotWeight, SpotWeightSampler};
use grana_render::{Digest, SplatChunk, SplatGeometry, SplatLevel, SplatStyle};
use grana_scene::{Item, ObjectSet, ObjectSetId, Scene, SelectionIndex};

use crate::spot::{self, Choice, Frame, LEVEL_COUNT};

const WEIGHT_FRAMES: usize = 48;

const COOLDOWN: u64 = 90;

const KEEP_TIERS: usize = 2;

pub(crate) struct SplatCache {
    sets: Vec<SetLevels>,
    tick: u64,
}

impl Default for SplatCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SplatCache {
    pub(crate) fn new() -> Self {
        Self {
            sets: Vec::new(),
            tick: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.sets.clear();
    }

    pub(crate) fn retain(&mut self, present: &[ObjectSetId]) {
        self.sets.retain(|entry| present.contains(&entry.set));
    }

    pub(crate) fn choose(
        &mut self,
        scene: &Scene,
        set: &ObjectSet,
        world_per_pixel: f32,
    ) -> Result<Choice, String> {
        let range = range(set, scene.time(), scene.frame_count());
        let projected = range[0] != range[1];
        let aggregated = set.object_count(scene.time()) >= spot::AGGREGATE_FLOOR;
        let stamp = set.revision().raw();
        let index = self.entry(set);
        let entry = &mut self.sets[index];
        if entry
            .ladder
            .as_ref()
            .is_none_or(|held| held.stamp != stamp || held.range != range)
        {
            let sampled = frames(scene, set)?;
            let ladder = spot::Ladder::over(&sampled);
            entry.ladder = Some(LadderSample {
                stamp,
                range,
                ladder,
            });
        }
        let ladder = entry.ladder.as_ref().and_then(|held| held.ladder);
        Ok(spot::choose(projected, aggregated, ladder, world_per_pixel))
    }

    fn entry(&mut self, set: &ObjectSet) -> usize {
        match self.sets.iter().position(|entry| entry.set == set.id()) {
            Some(index) => index,
            None => {
                self.sets.push(SetLevels {
                    set: set.id(),
                    weight: None,
                    ladder: None,
                    levels: std::array::from_fn(|_| Level::default()),
                    color: None,
                    visible: None,
                    seq: 0,
                });
                self.sets.len() - 1
            }
        }
    }

    pub(crate) fn prepare(
        &mut self,
        scene: &Scene,
        set: &ObjectSet,
        key: u64,
        choice: Choice,
        available: u64,
    ) -> Result<Prepared, String> {
        let range = range(set, scene.time(), scene.frame_count());
        let projected = range[0] != range[1];
        let present = (range[0]..=range[1]).any(|time| set.frame_stamp(time).is_some());
        let index = self.entry(set);
        self.tick += 1;
        let tick = self.tick;
        let entry = &mut self.sets[index];
        if !present {
            entry.levels = std::array::from_fn(|_| Level::default());
            entry.visible = None;
            return Ok(Prepared {
                chunks: Vec::new(),
                members: SplatMembers {
                    key,
                    set: set.id(),
                    levels: std::array::from_fn(|_| None),
                },
                used: 0,
            });
        }
        let stamp = set.revision().raw();
        if entry.weight.as_ref().is_none_or(|held| {
            held.stamp != stamp || held.range != range || held.projected != projected
        }) {
            entry.weight = Some(MeasuredWeight {
                stamp,
                range,
                projected,
                weight: measure_weight(set, range, projected)?,
            });
        }
        let weight = entry.weight.as_ref().and_then(|held| held.weight);
        let choice = if projected {
            Choice::Level(choice.level().max(1))
        } else {
            choice
        };
        let object_frames = frames(scene, set)?;
        let visible_stamp = visible_stamp(set, range, &object_frames);
        if entry
            .visible
            .as_ref()
            .is_none_or(|held| held.stamp != visible_stamp)
        {
            let mut times = Vec::with_capacity(object_frames.len());
            let mut flags = Vec::with_capacity(object_frames.len());
            for frame in &object_frames {
                let held = (0..frame.spots.len())
                    .map(|index| set.visible_object(frame.time, index))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?;
                times.push(frame.time);
                flags.push(held);
            }
            entry.visible = Some(Arc::new(VisibleFlags {
                stamp: visible_stamp,
                times,
                flags,
            }));
        }
        let visible_flags =
            Arc::clone(entry.visible.as_ref().expect("the visible flags are fresh"));
        let group_colored = set
            .localization()
            .is_some_and(grana_scene::LocalizationSource::group_colored);
        let per_object = object_frames.len() == 1 && !group_colored;
        let colors = if per_object {
            scene
                .object_colors(set)
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        let color = |index: usize, spot: &grana_object::Spot| -> [f32; 3] {
            if group_colored {
                grana_display::group_tint(spot.group())
            } else if per_object {
                colors
                    .as_ref()
                    .and_then(|colors| colors.get(index).copied())
                    .unwrap_or_else(|| set.color())
            } else {
                set.color()
            }
        };
        let visible = |time: u32, index: usize| {
            let at = visible_flags.times.partition_point(|held| *held < time);
            visible_flags.times.get(at) == Some(&time)
                && visible_flags
                    .flags
                    .get(at)
                    .and_then(|flags| flags.get(index))
                    .copied()
                    .unwrap_or(false)
        };
        let look = spot::Look {
            color: &color,
            visible: &visible,
            weight,
            categorical: group_colored,
        };
        let colored = if per_object {
            let state = set.object_coloring().state();
            let count = object_frames[0].spots.len();
            let table = scene.table_revision(set.id());
            let revision = set.revision().raw();
            let fresh = entry.color.as_ref().is_none_or(|held| {
                held.state != state
                    || held.color != set.color()
                    || held.count != count
                    || held.table != table
                    || held.revision != revision
            });
            if fresh {
                entry.seq += 1;
                entry.color = Some(ColorSample {
                    state,
                    color: set.color(),
                    count,
                    table,
                    revision,
                    stamp: stamp_of(&[set.id().raw(), entry.seq]),
                });
            }
            entry
                .color
                .as_ref()
                .expect("the color sample is fresh")
                .stamp
        } else {
            color_stamp(set, group_colored)
        };
        let shape = set.shape().raw();
        let opacity = u64::from(set.opacity().to_bits());
        let appearance = appearance_stamp(set, range);
        let mut chosen = None;
        for tier in choice.level()..LEVEL_COUNT {
            let level = &mut entry.levels[tier as usize];
            let rung = match tier {
                0 => Choice::Full,
                tier => Choice::Level(tier),
            };
            let kind = spot::kind(&object_frames, rung);
            let data = data_stamp(set, tier, range);
            let geometry = match kind {
                spot::Kind::Cells => stamp_of(&[data, shape, colored, appearance]),
                spot::Kind::Spots => stamp_of(&[data]),
            };
            let style = match kind {
                spot::Kind::Cells => stamp_of(&[geometry, opacity]),
                spot::Kind::Spots => stamp_of(&[data, shape, colored, appearance, opacity]),
            };
            let refused = stamp_of(&[geometry, available]);
            if level.refused == Some(refused) {
                continue;
            }
            level.refused = None;
            if level
                .geometry
                .as_ref()
                .is_none_or(|held| held.stamp != geometry)
            {
                let pickable = match kind {
                    spot::Kind::Spots => true,
                    spot::Kind::Cells => object_frames.len() == 1,
                };
                let built = spot::geometry(&object_frames, kind, tier, look, pickable);
                level.geometry = Some(CachedGeometry {
                    stamp: geometry,
                    members: built
                        .members
                        .as_ref()
                        .map(|members| Arc::new(members.clone())),
                    cells: Arc::clone(&built.cells),
                    paint: built.paint,
                });
                level.style = None;
            }
            if level.style.as_ref().is_none_or(|held| held.stamp != style) {
                let held = level
                    .geometry
                    .as_ref()
                    .expect("the level geometry is cached before its styles");
                let styles = spot::styles(&held.paint, set.opacity(), look);
                level.style = Some(CachedStyle {
                    stamp: style,
                    styles: Arc::new(styles),
                });
            }
            let held = level
                .geometry
                .as_ref()
                .expect("the active level holds its geometry");
            let bytes = grana_render::splat_bytes(held.cells.len() as u64);
            if held.cells.len() <= spot::SPLAT_LIMIT && bytes <= available {
                level.used = tick;
                chosen = Some((tier, bytes));
                break;
            }
            level.refused = Some(refused);
            level.geometry = None;
            level.style = None;
        }
        let Some((tier, used)) = chosen else {
            entry.evict(tick, None);
            return Ok(Prepared {
                chunks: Vec::new(),
                members: SplatMembers {
                    key,
                    set: set.id(),
                    levels: std::array::from_fn(|_| None),
                },
                used: 0,
            });
        };
        let level = &entry.levels[tier as usize];
        let held = level
            .geometry
            .as_ref()
            .expect("the active level holds its geometry");
        let held_style = level
            .style
            .as_ref()
            .expect("the active level holds its styles");
        let mut members = std::array::from_fn(|_| None);
        members[tier as usize] = held.members.as_ref().map(Arc::clone);
        let chunk = SplatChunk::new(
            key,
            tier,
            true,
            SplatLevel::new(
                held.stamp,
                held_style.stamp,
                Arc::clone(&held.cells),
                Arc::clone(&held_style.styles),
            ),
        )
        .pickable(held.members.is_some());
        entry.evict(tick, Some(tier));
        Ok(Prepared {
            chunks: vec![chunk],
            members: SplatMembers {
                key,
                set: set.id(),
                levels: members,
            },
            used,
        })
    }
}

struct CachedGeometry {
    stamp: u64,
    members: Option<Arc<Vec<u32>>>,
    cells: Arc<Vec<SplatGeometry>>,
    paint: spot::Paint,
}

struct CachedStyle {
    stamp: u64,
    styles: Arc<Vec<SplatStyle>>,
}

#[derive(Default)]
struct Level {
    geometry: Option<CachedGeometry>,
    style: Option<CachedStyle>,
    used: u64,
    refused: Option<u64>,
}

impl SetLevels {
    fn evict(&mut self, tick: u64, active: Option<u8>) {
        let mut resident = self
            .levels
            .iter()
            .enumerate()
            .filter(|(tier, level)| {
                Some(*tier as u8) != active && (level.geometry.is_some() || level.style.is_some())
            })
            .map(|(tier, level)| (level.used, tier))
            .collect::<Vec<_>>();
        resident.sort_unstable_by_key(|(used, tier)| (std::cmp::Reverse(*used), *tier));
        for (rank, (used, tier)) in resident.into_iter().enumerate() {
            if rank < KEEP_TIERS && tick.saturating_sub(used) <= COOLDOWN {
                continue;
            }
            self.levels[tier].geometry = None;
            self.levels[tier].style = None;
        }
    }
}

pub(crate) fn range(set: &ObjectSet, time: u32, frames: u32) -> [u32; 2] {
    set.localization()
        .map_or([time, time], |source| source.projected_frames(time, frames))
}

pub(crate) fn frames(scene: &Scene, set: &ObjectSet) -> Result<Vec<Frame>, String> {
    let [start, end] = range(set, scene.time(), scene.frame_count());
    let mut held = Vec::new();
    for time in start..=end {
        match set.spot_frame(time) {
            Ok(Some(spots)) => held.push(Frame::new(time, spots)),
            Ok(None) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(held)
}

fn measure_weight(
    set: &ObjectSet,
    range: [u32; 2],
    projected: bool,
) -> Result<Option<SpotWeight>, String> {
    if set.localization().is_none() {
        return Ok(None);
    }
    let sampled = if projected {
        sample_frames(range[0], range[1])
    } else {
        sample_frames(0, set.frame_count().saturating_sub(1))
    };
    let mut picked = Vec::with_capacity(sampled.len());
    for time in sampled {
        match set.spot_frame(time) {
            Ok(Some(spots)) => picked.push(spots),
            Ok(None) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let total = picked.iter().map(|spots| spots.len()).sum::<usize>();
    if total == 0 {
        return Ok(None);
    }
    let mut sampler = SpotWeightSampler::new(total);
    for spots in &picked {
        sampler.push(spots.spots());
    }
    Ok(Some(sampler.finish()))
}

fn sample_frames(start: u32, end: u32) -> Vec<u32> {
    if end <= start {
        return vec![start];
    }
    let span = u64::from(end - start);
    let sampled = (span + 1).min(WEIGHT_FRAMES as u64);
    (0..sampled)
        .map(|index| start + (index * span / (sampled - 1)) as u32)
        .collect()
}

pub(crate) struct Prepared {
    pub(crate) chunks: Vec<SplatChunk>,
    pub(crate) members: SplatMembers,
    pub(crate) used: u64,
}

#[derive(Clone)]
pub(crate) struct SplatMembers {
    key: u64,
    set: ObjectSetId,
    levels: [Option<Arc<Vec<u32>>>; LEVEL_COUNT as usize],
}

impl SplatMembers {
    pub(crate) fn new(key: u64, set: ObjectSetId, members: Vec<u32>) -> Self {
        let mut levels = std::array::from_fn(|_| None);
        levels[0] = Some(Arc::new(members));
        Self { key, set, levels }
    }

    pub(crate) fn standalone(key: u64, set: ObjectSetId, count: usize) -> Self {
        Self::new(key, set, vec![crate::spot::STANDALONE; count])
    }

    pub(crate) fn key(&self) -> u64 {
        self.key
    }

    pub(crate) fn resolve(&self, level: u8, index: u32) -> Option<(ObjectSetId, u32)> {
        let members = self.levels.get(level as usize)?.as_ref()?;
        members
            .get(index as usize)
            .map(|member| (self.set, *member))
    }
}

struct SetLevels {
    set: ObjectSetId,
    weight: Option<MeasuredWeight>,
    ladder: Option<LadderSample>,
    levels: [Level; LEVEL_COUNT as usize],
    color: Option<ColorSample>,
    visible: Option<Arc<VisibleFlags>>,
    seq: u64,
}

struct VisibleFlags {
    stamp: u64,
    times: Vec<u32>,
    flags: Vec<Vec<bool>>,
}

fn visible_stamp(set: &ObjectSet, range: [u32; 2], frames: &[Frame]) -> u64 {
    let mut digest = Digest::new();
    digest.mix(set.revision().raw());
    digest.mix(set.shape().raw());
    digest.mix(range[0] as u64 * (u32::MAX as u64 + 1) + range[1] as u64);
    digest.mix(set.hidden_count() as u64);
    let filter = set
        .localization()
        .map_or(grana_object::LocalizationFilter::NONE, |source| {
            source.spec().filter()
        });
    digest.real(filter.photons());
    digest.real(filter.precision());
    for frame in frames {
        digest.mix(frame.time as u64);
        digest.mix(frame.spots.len() as u64);
        digest.mix(
            set.frame_geometry(frame.time)
                .map_or(u64::MAX, |held| held.raw()),
        );
        digest.mix(
            set.frame_appearance(frame.time)
                .map_or(u64::MAX, |held| held.raw()),
        );
    }
    digest.finish()
}

struct ColorSample {
    state: grana_display::ColorState<grana_scene::ObjectColor>,
    color: [f32; 3],
    count: usize,
    table: Option<u64>,
    revision: u64,
    stamp: u64,
}

struct MeasuredWeight {
    stamp: u64,
    range: [u32; 2],
    projected: bool,
    weight: Option<SpotWeight>,
}

struct LadderSample {
    stamp: u64,
    range: [u32; 2],
    ladder: Option<spot::Ladder>,
}

fn data_stamp(set: &ObjectSet, level: u8, range: [u32; 2]) -> u64 {
    let mut digest = Digest::new();
    digest.mix(set.id().raw());
    for time in range[0]..=range[1] {
        digest.mix(set.frame_geometry(time).map_or(u64::MAX, |held| held.raw()));
    }
    digest.mix(u64::from(level));
    digest.finish()
}

fn appearance_stamp(set: &ObjectSet, range: [u32; 2]) -> u64 {
    let mut digest = Digest::new();
    for time in range[0]..=range[1] {
        digest.mix(
            set.frame_appearance(time)
                .map_or(u64::MAX, |held| held.raw()),
        );
    }
    digest.finish()
}

fn color_stamp(set: &ObjectSet, group_colored: bool) -> u64 {
    let mut digest = Digest::new();
    digest.flag(group_colored);
    if group_colored {
        return digest.finish();
    }
    for component in set.color() {
        digest.real(component);
    }
    digest.finish()
}

fn stamp_of(words: &[u64]) -> u64 {
    let mut digest = Digest::new();
    for word in words {
        digest.mix(*word);
    }
    digest.finish()
}

pub(crate) fn selection_digest(index: &SelectionIndex, set: &ObjectSet) -> u64 {
    let mut digest = Digest::new();
    for held in index.in_set(set.id()) {
        digest.mix(match held.item {
            Item::Object(id) => u64::from(id.raw()) * 2,
            Item::Track(id) => u64::from(id.raw()) * 2 + 1,
        });
    }
    digest.finish()
}
