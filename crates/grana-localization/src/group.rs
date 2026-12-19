use std::collections::HashMap;

use grana_display::{CATEGORICAL, group_tint};
use grana_volume::srgb_to_linear;

const TRACKED: usize = 32;

const NANOMETRES_PER_MICROMETRE: f64 = 1000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct GroupStat {
    group: Option<u32>,
    localizations: u64,
    precision: f32,
    photons: f32,
    tint: [f32; 3],
}

impl GroupStat {
    pub fn checked(
        group: Option<u32>,
        localizations: u64,
        precision: f32,
        photons: f32,
        tint: [f32; 3],
    ) -> Option<Self> {
        if localizations == 0
            || !precision.is_finite()
            || precision < 0.0
            || !photons.is_finite()
            || photons < 0.0
            || tint
                .iter()
                .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return None;
        }
        Some(Self {
            group,
            localizations,
            precision,
            photons,
            tint,
        })
    }

    pub fn group(&self) -> Option<u32> {
        self.group
    }

    pub fn localizations(&self) -> u64 {
        self.localizations
    }

    pub fn precision(&self) -> f32 {
        self.precision
    }

    pub fn photons(&self) -> f32 {
        self.photons
    }

    pub fn tint(&self) -> [f32; 3] {
        self.tint
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groups {
    stats: Vec<GroupStat>,
    chromatic: bool,
    total: usize,
}

impl Groups {
    pub const MAXIMUM: usize = TRACKED;

    pub fn checked(stats: Vec<GroupStat>, total: usize) -> Option<Self> {
        if stats.is_empty() {
            return (total == 0).then_some(Self {
                stats,
                chromatic: false,
                total,
            });
        }
        if total < stats.len() || stats.len() > TRACKED {
            return None;
        }
        let chromatic = (2..=CATEGORICAL.len()).contains(&stats.len());
        Some(Self {
            stats,
            chromatic,
            total,
        })
    }

    pub fn stats(&self) -> &[GroupStat] {
        &self.stats
    }

    pub(crate) fn chromatic(&self) -> bool {
        self.chromatic
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn truncated(&self) -> bool {
        self.total > self.stats.len()
    }

    pub(super) fn tint_slot(&self, group: Option<u32>) -> u8 {
        self.stats
            .iter()
            .position(|stat| stat.group == group)
            .map_or(u8::MAX, |slot| slot as u8)
    }

    pub(super) fn slot_tint(&self, slot: u8) -> [f32; 3] {
        self.stats
            .get(slot as usize)
            .map_or(grana_display::GROUP_NEUTRAL, |stat| stat.tint)
    }
}

pub(super) struct Tally {
    entries: Vec<Entry>,
    index: HashMap<Option<u32>, usize>,
    held: Option<(Option<u32>, usize)>,
}

struct Entry {
    group: Option<u32>,
    localizations: u64,
    sigma: f64,
    quality: f64,
}

impl Tally {
    pub(super) fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            held: None,
        }
    }

    pub(super) fn push(&mut self, group: Option<u32>, sigma: f64, quality: f64) {
        let at = match self.held {
            Some((known, at)) if known == group => at,
            _ => {
                let at = match self.index.get(&group) {
                    Some(at) => *at,
                    None => {
                        let at = self.entries.len();
                        self.entries.push(Entry {
                            group,
                            localizations: 0,
                            sigma: 0.0,
                            quality: 0.0,
                        });
                        self.index.insert(group, at);
                        at
                    }
                };
                self.held = Some((group, at));
                at
            }
        };
        let entry = &mut self.entries[at];
        entry.localizations += 1;
        entry.sigma += sigma;
        entry.quality += quality;
    }

    pub(super) fn finish(mut self) -> Groups {
        let total = self.entries.len();
        self.entries
            .sort_by_key(|entry| std::cmp::Reverse(entry.localizations));
        self.entries.truncate(TRACKED);
        let chromatic = (2..=CATEGORICAL.len()).contains(&self.entries.len());
        let stats = self
            .entries
            .into_iter()
            .map(|entry| GroupStat {
                group: entry.group,
                localizations: entry.localizations,
                precision: (entry.sigma / entry.localizations as f64 * NANOMETRES_PER_MICROMETRE)
                    as f32,
                photons: (entry.quality / entry.localizations as f64) as f32,
                tint: srgb_to_linear(group_tint(entry.group)),
            })
            .collect();
        Groups {
            stats,
            chromatic,
            total,
        }
    }
}
