use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::VecDeque;

use grana_render::Detail;
use grana_scene::Scene;
use grana_sync::Cancel;
use grana_volume::{BrickGrid, BrickRequest, PackedBrick, Pyramid, fill_is_background};
use rayon::prelude::*;

use crate::plan::{self, Plan};
use crate::task::Bricks;

const CHUNK: usize = 1024;

const CACHE_LIMIT: u64 = 2 << 30;

pub(crate) struct Probe {
    pub(crate) detail: Detail,
    pub(crate) hollow: Vec<(u32, usize, Vec<u32>)>,
    pub(crate) cache: Cache,
}

pub(crate) struct Scan<'a> {
    pub(crate) plan: &'a Plan,
    pub(crate) pyramid: &'a Pyramid,
    pub(crate) scene: &'a Scene,
    pub(crate) bricks: &'a dyn Bricks,
    pub(crate) limit: usize,
    pub(crate) cancel: &'a Cancel,
    pub(crate) progress: &'a mut dyn FnMut(u32, u32),
}

pub(crate) fn scan(scan: Scan<'_>) -> Result<Option<Probe>, grana_i18n::Fault> {
    let Scan {
        plan,
        pyramid,
        scene,
        bricks,
        limit,
        cancel,
        progress,
    } = scan;
    assert!(limit > 0, "an export that probes holds at least one brick");
    let size = plan.size().to_array();
    let mut views = plan
        .poses()
        .iter()
        .map(|pose| {
            let camera = plan::camera(&pose.camera);
            (
                pose.time,
                grana_render::demanded(pyramid, &camera, size, plan.region(), 0),
            )
        })
        .collect::<Vec<_>>();
    for (_, levels) in views.iter_mut() {
        for demand in levels.iter_mut() {
            demand.bricks_mut().sort_unstable();
        }
    }
    let total = views
        .iter()
        .flat_map(|(_, levels)| levels.iter())
        .map(|demand| demand.bricks().len())
        .sum::<usize>() as u32;
    let finest = views
        .iter()
        .flat_map(|(_, levels)| levels.iter())
        .map(|demand| demand.level())
        .min()
        .unwrap_or(0);
    let mut visited = 0u32;
    let mut known = HashMap::<(u32, usize, u32), bool>::new();
    let mut summaries = HashMap::<(u32, usize), Vec<u64>>::new();
    let mut probed = BTreeSet::<(u32, usize)>::new();
    let cache_bytes = (limit as u64).saturating_mul(pyramid.brick_bytes().max(1));
    let mut cache = Cache::new(cache_bytes.min(CACHE_LIMIT));
    let mut counts = Vec::with_capacity(views.len());
    'views: for (time, levels) in &views {
        let warps = scene.drift_warps(*time);
        let summarized = warps.identity();
        let mut count = 0usize;
        for demand in levels {
            let summary = if summarized {
                probed.insert((*time, demand.level()));
                bricks.hollow(demand.level(), *time)
            } else {
                None
            };
            if let Some(words) = &summary {
                summaries.insert((*time, demand.level()), words.clone());
            }
            let grid = BrickGrid::new(pyramid.level(demand.level()).extent());
            for chunk in demand.bricks().chunks(CHUNK) {
                if cancel.cancelled() {
                    persist(&probed, &summaries, &known, bricks);
                    return Ok(None);
                }
                let mut fresh = Vec::with_capacity(chunk.len());
                for index in chunk {
                    match known.get(&(*time, demand.level(), *index)) {
                        Some(true) => {}
                        Some(false) => count += 1,
                        None => {
                            if summary
                                .as_ref()
                                .is_some_and(|words| hollow_bit(words, *index))
                            {
                                known.insert((*time, demand.level(), *index), true);
                            } else {
                                fresh.push(*index);
                            }
                        }
                    }
                }
                if count > limit {
                    counts.push(count);
                    break 'views;
                }
                let probed = fresh
                    .par_iter()
                    .map(|index| {
                        let request =
                            BrickRequest::new(*time, demand.level(), grid.coord(*index as usize));
                        let Some(fill) = bricks
                            .empty(request, &warps)
                            .map_err(|error| grana_i18n::Fault::external(error.to_string()))?
                        else {
                            let data = bricks
                                .read(request, &warps)
                                .map_err(|error| grana_i18n::Fault::external(error.to_string()))?;
                            let packed = PackedBrick::of(&data, pyramid, request.channels);
                            let empty = packed.empty();
                            return Ok((*index, Some((request, packed)), empty));
                        };
                        Ok((
                            *index,
                            None,
                            fill_is_background(pyramid, fill, request.channels),
                        ))
                    })
                    .collect::<Result<Vec<_>, grana_i18n::Fault>>()?;
                for (index, packed, hollow) in probed {
                    known.insert((*time, demand.level(), index), hollow);
                    if hollow {
                        continue;
                    }
                    count += 1;
                    if let Some((request, packed)) = packed {
                        cache.insert(request, packed);
                    }
                    if count > limit {
                        counts.push(count);
                        break 'views;
                    }
                }
                visited += chunk.len() as u32;
                progress(visited, total);
            }
        }
        counts.push(count);
    }
    persist(&probed, &summaries, &known, bricks);
    Ok(Some(Probe {
        detail: Detail::new(finest, counts.iter().copied().max().unwrap_or(0)),
        hollow: group(&known),
        cache,
    }))
}

fn persist(
    probed: &BTreeSet<(u32, usize)>,
    summaries: &HashMap<(u32, usize), Vec<u64>>,
    known: &HashMap<(u32, usize, u32), bool>,
    bricks: &dyn Bricks,
) {
    for (time, level) in probed {
        let mut words = summaries.get(&(*time, *level)).cloned().unwrap_or_default();
        for ((held, held_level, index), hollow) in known {
            if *hollow && held == time && held_level == level {
                set_hollow_bit(&mut words, *index);
            }
        }
        bricks.save_hollow(*level, *time, &words);
    }
}

fn hollow_bit(words: &[u64], index: u32) -> bool {
    let word = (index / 64) as usize;
    words
        .get(word)
        .is_some_and(|held| (held >> (index % 64)) & 1 == 1)
}

fn set_hollow_bit(words: &mut Vec<u64>, index: u32) {
    let word = (index / 64) as usize;
    words.resize(word + 1, 0);
    words[word] |= 1u64 << (index % 64);
}

fn group(known: &HashMap<(u32, usize, u32), bool>) -> Vec<(u32, usize, Vec<u32>)> {
    let mut grouped = BTreeMap::<(u32, usize), Vec<u32>>::new();
    for ((time, level, index), hollow) in known {
        if *hollow {
            grouped.entry((*time, *level)).or_default().push(*index);
        }
    }
    grouped
        .into_iter()
        .map(|((time, level), mut indices)| {
            indices.sort_unstable();
            (time, level, indices)
        })
        .collect()
}

pub(crate) struct Cache {
    entries: HashMap<BrickRequest, PackedBrick>,
    order: VecDeque<BrickRequest>,
    bytes: u64,
    limit: u64,
}

impl Cache {
    pub(crate) fn empty() -> Self {
        Self::new(0)
    }

    fn new(limit: u64) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            limit,
        }
    }

    pub(crate) fn grow(&mut self, limit: u64) {
        self.limit = limit;
    }

    pub(crate) fn insert(&mut self, request: BrickRequest, packed: PackedBrick) {
        let bytes = packed.bytes();
        if bytes > self.limit || self.entries.contains_key(&request) {
            return;
        }
        self.bytes += bytes;
        self.entries.insert(request, packed);
        self.order.push_back(request);
        while self.bytes > self.limit {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(dropped) = self.entries.remove(&oldest) {
                self.bytes -= dropped.bytes();
            }
        }
    }

    pub(crate) fn get(&self, request: &BrickRequest) -> Option<&PackedBrick> {
        self.entries.get(request)
    }

    pub(crate) fn accepts(&self, bytes: u64) -> bool {
        bytes <= self.limit
    }
}

#[cfg(test)]
mod tests {
    use super::{hollow_bit, persist, set_hollow_bit};
    use crate::task::Bricks;
    use grana_volume::{BrickData, BrickRequest, NoData};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recording {
        saved: Mutex<Vec<(usize, u32, Vec<u64>)>>,
    }

    impl Bricks for Recording {
        fn read(&self, _: BrickRequest, _: &grana_warp::Warps) -> Result<BrickData, String> {
            unreachable!("persist never reads")
        }

        fn empty(&self, _: BrickRequest, _: &grana_warp::Warps) -> Result<Option<NoData>, String> {
            unreachable!("persist never probes")
        }

        fn save_hollow(&self, level: usize, time: u32, words: &[u64]) {
            self.saved
                .lock()
                .expect("the recording lock")
                .push((level, time, words.to_vec()));
        }
    }

    #[test]
    fn hollow_bits_round_trip_and_stay_in_bounds() {
        let mut words = Vec::new();
        assert!(!hollow_bit(&words, 0));
        set_hollow_bit(&mut words, 65);
        assert!(hollow_bit(&words, 65));
        assert!(!hollow_bit(&words, 64));
        assert!(!hollow_bit(&words, 10_000));
    }

    #[test]
    fn persist_merges_newly_known_hollow_bricks_into_the_summary() {
        let bricks = Recording::default();
        let probed = [(2u32, 1usize)].into_iter().collect();
        let summaries = [((2u32, 1usize), vec![0b101u64])].into_iter().collect();
        let known = [
            ((2u32, 1usize, 0u32), true),
            ((2u32, 1usize, 3u32), true),
            ((2u32, 1usize, 4u32), false),
            ((2u32, 0usize, 5u32), true),
        ]
        .into_iter()
        .collect();
        persist(&probed, &summaries, &known, &bricks);
        let saved = bricks.saved.lock().expect("the recording lock");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].0, 1);
        assert_eq!(saved[0].1, 2);
        assert_eq!(saved[0].2, vec![0b1101u64]);
    }
}
