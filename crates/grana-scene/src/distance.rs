use grana_measure::profile::{DistanceProfile, DistanceSide};

use crate::object_set::ObjectSetId;
use crate::scene::Scene;
use crate::state::{HASH_OFFSET, mix};

#[derive(Clone, Debug, PartialEq)]
pub struct DistanceProfileEntry {
    set: ObjectSetId,
    profile: DistanceProfile,
}

impl DistanceProfileEntry {
    pub fn new(set: ObjectSetId, profile: DistanceProfile) -> Self {
        Self { set, profile }
    }

    pub fn set(&self) -> ObjectSetId {
        self.set
    }

    pub fn profile(&self) -> &DistanceProfile {
        &self.profile
    }

    pub fn into_parts(self) -> (ObjectSetId, DistanceProfile) {
        (self.set, self.profile)
    }

    fn document(&self) -> u64 {
        let mut hash = mix(HASH_OFFSET, self.set.raw());
        hash = mix(hash, u64::from(self.profile.bin_width().to_bits()));
        for name in self.profile.names() {
            for byte in name.bytes() {
                hash = mix(hash, u64::from(byte));
            }
            hash = mix(hash, 0xff);
        }
        for side in [DistanceSide::Inside, DistanceSide::Outside] {
            hash = mix(hash, self.profile.bin_count(side) as u64);
            for bin in self.profile.bins(side) {
                for stat in bin.stats() {
                    hash = mix(hash, stat.voxels());
                    hash = mix(hash, stat.mean().to_bits());
                    hash = mix(hash, stat.deviation().to_bits());
                }
            }
        }
        hash
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DistanceProfiles {
    entries: Vec<DistanceProfileEntry>,
}

impl Default for DistanceProfiles {
    fn default() -> Self {
        Self::new()
    }
}

impl DistanceProfiles {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, set: ObjectSetId) -> Option<&DistanceProfile> {
        self.entries
            .iter()
            .find(|entry| entry.set == set)
            .map(|entry| &entry.profile)
    }

    pub fn iter(&self) -> impl Iterator<Item = (ObjectSetId, &DistanceProfile)> {
        self.entries.iter().map(|entry| (entry.set, &entry.profile))
    }

    pub fn install(&mut self, set: ObjectSetId, profile: DistanceProfile) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.set == set) {
            if entry.profile == profile {
                return false;
            }
            entry.profile = profile;
            return true;
        }
        self.entries.push(DistanceProfileEntry::new(set, profile));
        true
    }

    pub fn remove(&mut self, set: ObjectSetId) -> bool {
        let Some(position) = self.entries.iter().position(|entry| entry.set == set) else {
            return false;
        };
        self.entries.remove(position);
        true
    }

    pub fn retain(&mut self, keep: impl Fn(ObjectSetId) -> bool) {
        self.entries.retain(|entry| keep(entry.set));
    }

    pub fn clear(&mut self) -> bool {
        let held = !self.entries.is_empty();
        self.entries.clear();
        held
    }

    pub fn state(&self) -> Vec<DistanceProfileEntry> {
        self.entries.clone()
    }

    pub fn restore(&mut self, entries: Vec<DistanceProfileEntry>) {
        assert!(
            entries.iter().enumerate().all(|(index, entry)| {
                entries[..index].iter().all(|held| held.set != entry.set)
            }),
            "a scene holds one distance profile per object set"
        );
        self.entries = entries;
    }

    pub fn scaled(&mut self, factor: f32) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        for entry in &mut self.entries {
            entry.profile = entry.profile.scaled(factor);
        }
        true
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for entry in &self.entries {
            hash = mix(hash, entry.document());
        }
        hash
    }
}

impl Scene {
    pub fn distance_profile(&self, set: ObjectSetId) -> Option<&DistanceProfile> {
        self.distance_profiles.get(set)
    }

    pub fn install_distance_profile(&mut self, set: ObjectSetId, profile: DistanceProfile) -> bool {
        if self.objects.get(set).is_none() {
            return false;
        }
        self.distance_profiles.install(set, profile)
    }

    pub fn clear_distance_profile(&mut self, set: ObjectSetId) -> bool {
        self.distance_profiles.remove(set)
    }

    pub fn clear_distance_profiles(&mut self) -> bool {
        self.distance_profiles.clear()
    }

    pub fn prune_distance_profiles(&mut self) {
        let objects = &self.objects;
        self.distance_profiles
            .retain(|set| objects.get(set).is_some());
    }
}
