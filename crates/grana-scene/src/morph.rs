use grana_object::{MorphAxis, MorphProfile as ObjectProfile, MorphSample, ObjectId};

use crate::object_set::ObjectSetId;
use crate::scene::Scene;
use crate::state::{HASH_OFFSET, mix};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MorphProfileId(u64);

impl MorphProfileId {
    pub const FIRST: Self = Self(1);

    pub fn from_raw(raw: u64) -> Option<Self> {
        (raw > 0).then_some(Self(raw))
    }

    pub fn raw(self) -> u64 {
        self.0
    }

    fn issue(&mut self) -> Self {
        let id = *self;
        self.0 = self
            .0
            .checked_add(1)
            .expect("the morph profile ids stay inside the counter");
        id
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MorphProfile {
    set: ObjectSetId,
    object: ObjectId,
    frame: u32,
    shape: ObjectProfile,
}

impl MorphProfile {
    pub fn new(set: ObjectSetId, object: ObjectId, frame: u32, shape: ObjectProfile) -> Self {
        Self {
            set,
            object,
            frame,
            shape,
        }
    }

    pub fn set(&self) -> ObjectSetId {
        self.set
    }

    pub fn object(&self) -> ObjectId {
        self.object
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn shape(&self) -> &ObjectProfile {
        &self.shape
    }

    pub fn axis(&self) -> MorphAxis {
        self.shape.axis()
    }

    pub fn direction(&self) -> [f32; 3] {
        self.shape.direction()
    }

    pub fn start(&self) -> [f32; 3] {
        self.shape.start()
    }

    pub fn length(&self) -> f32 {
        self.shape.length()
    }

    pub fn samples(&self) -> &[MorphSample] {
        self.shape.samples()
    }

    pub fn station(&self) -> usize {
        self.shape.station()
    }

    pub fn contours(&self) -> &[Vec<[f32; 2]>] {
        self.shape.contours()
    }

    pub fn offset(&self) -> f32 {
        self.shape.offset()
    }

    pub fn width(&self) -> f32 {
        self.shape.width()
    }

    pub fn area(&self) -> f32 {
        self.shape.area()
    }

    pub fn perimeter(&self) -> f32 {
        self.shape.perimeter()
    }

    pub fn section_point(&self) -> [f32; 3] {
        self.shape.section_point()
    }

    pub fn peak(&self) -> (f32, f32) {
        self.shape.peak()
    }

    pub(crate) fn with_shape(&self, shape: ObjectProfile) -> Self {
        Self {
            set: self.set,
            object: self.object,
            frame: self.frame,
            shape,
        }
    }

    fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        hash = mix(hash, self.set.raw());
        hash = mix(hash, u64::from(self.object.raw()));
        hash = mix(hash, u64::from(self.frame));
        hash = mix(hash, u64::from(self.shape.axis().index()));
        if let MorphAxis::Custom(direction) = self.shape.axis() {
            for value in direction {
                hash = mix(hash, u64::from(value.to_bits()));
            }
        }
        for value in self.shape.direction() {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        for value in self.shape.start() {
            hash = mix(hash, u64::from(value.to_bits()));
        }
        hash = mix(hash, u64::from(self.shape.length().to_bits()));
        hash = mix(hash, self.shape.samples().len() as u64);
        for sample in self.shape.samples() {
            for value in [
                sample.offset(),
                sample.width(),
                sample.area(),
                sample.perimeter(),
            ] {
                hash = mix(hash, u64::from(value.to_bits()));
            }
        }
        hash = mix(hash, self.shape.station() as u64);
        hash = mix(hash, self.shape.contours().len() as u64);
        for contour in self.shape.contours() {
            hash = mix(hash, contour.len() as u64);
            for point in contour {
                hash = mix(hash, u64::from(point[0].to_bits()));
                hash = mix(hash, u64::from(point[1].to_bits()));
            }
        }
        hash
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MorphProfiles {
    entries: Vec<(MorphProfileId, MorphProfile)>,
    next: MorphProfileId,
}

impl Default for MorphProfiles {
    fn default() -> Self {
        Self::new()
    }
}

impl MorphProfiles {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next: MorphProfileId::FIRST,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &MorphProfile> {
        self.entries.iter().map(|(_, profile)| profile)
    }

    pub fn entries(&self) -> impl Iterator<Item = (MorphProfileId, &MorphProfile)> {
        self.entries.iter().map(|(id, profile)| (*id, profile))
    }

    pub fn get(&self, id: MorphProfileId) -> Option<&MorphProfile> {
        self.entries
            .iter()
            .find(|(held, _)| *held == id)
            .map(|(_, profile)| profile)
    }

    pub fn for_object(
        &self,
        set: ObjectSetId,
        frame: u32,
        object: ObjectId,
    ) -> impl Iterator<Item = (MorphProfileId, &MorphProfile)> {
        self.entries
            .iter()
            .filter(move |(_, profile)| {
                profile.set == set && profile.frame == frame && profile.object == object
            })
            .map(|(id, profile)| (*id, profile))
    }

    pub fn add(&mut self, profile: MorphProfile) -> MorphProfileId {
        let id = self.next.issue();
        self.entries.push((id, profile));
        id
    }

    pub fn remove(&mut self, id: MorphProfileId) -> bool {
        let Some(position) = self.entries.iter().position(|(held, _)| *held == id) else {
            return false;
        };
        self.entries.remove(position);
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn replace(&mut self, id: MorphProfileId, profile: MorphProfile) -> bool {
        let Some((_, held)) = self.entries.iter_mut().find(|(held, _)| *held == id) else {
            return false;
        };
        if *held == profile {
            return false;
        }
        *held = profile;
        true
    }

    pub fn retain(&mut self, keep: impl Fn(&MorphProfile) -> bool) {
        self.entries.retain(|(_, profile)| keep(profile));
    }

    pub fn state(&self) -> Vec<MorphProfile> {
        self.entries
            .iter()
            .map(|(_, profile)| profile.clone())
            .collect()
    }

    pub fn restore(&mut self, profiles: Vec<MorphProfile>) {
        let entries = profiles
            .into_iter()
            .map(|profile| (self.next.issue(), profile))
            .collect();
        self.entries = entries;
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for (_, profile) in &self.entries {
            hash = mix(hash, profile.document());
        }
        hash
    }
}

impl Scene {
    pub fn morph_profile(
        &mut self,
        set: ObjectSetId,
        frame: u32,
        object: ObjectId,
        axis: MorphAxis,
    ) -> Result<Option<MorphProfileId>, grana_base::fault::Fault> {
        let Some(shape) = self.objects.morph_profile(set, frame, object, axis, None)? else {
            return Ok(None);
        };
        let profile = MorphProfile::new(set, object, frame, shape);
        Ok(Some(self.profiles.add(profile)))
    }

    pub fn set_morph_axis(
        &mut self,
        id: MorphProfileId,
        axis: MorphAxis,
    ) -> Result<bool, grana_base::fault::Fault> {
        let Some(profile) = self.profiles.get(id).cloned() else {
            return Ok(false);
        };
        let Some(shape) = self.objects.morph_profile(
            profile.set,
            profile.frame,
            profile.object,
            axis,
            Some(profile.station()),
        )?
        else {
            return Ok(false);
        };
        Ok(self.profiles.replace(id, profile.with_shape(shape)))
    }

    pub fn set_morph_station(
        &mut self,
        id: MorphProfileId,
        station: usize,
    ) -> Result<bool, grana_base::fault::Fault> {
        let Some(profile) = self.profiles.get(id).cloned() else {
            return Ok(false);
        };
        if station >= profile.samples().len() {
            return Ok(false);
        }
        let offset = profile.samples()[station].offset();
        let contours = self
            .objects
            .morph_section(
                profile.set,
                profile.frame,
                profile.object,
                profile.direction(),
                profile.start(),
                offset,
            )?
            .unwrap_or_default();
        let shape = profile.shape().with_section(station, contours);
        Ok(self.profiles.replace(id, profile.with_shape(shape)))
    }

    pub fn remove_morph_profile(&mut self, id: MorphProfileId) -> bool {
        self.profiles.remove(id)
    }

    pub fn refresh_morph_profiles(&mut self) -> Result<(), grana_base::fault::Fault> {
        let entries = self
            .profiles
            .entries()
            .map(|(id, profile)| (id, profile.clone()))
            .collect::<Vec<_>>();
        let mut updates = Vec::with_capacity(entries.len());
        for (id, profile) in entries {
            let shape = self.objects.morph_profile(
                profile.set(),
                profile.frame(),
                profile.object(),
                profile.axis(),
                Some(profile.station()),
            )?;
            updates.push((id, profile, shape));
        }
        for (id, profile, shape) in updates {
            match shape {
                Some(shape) => {
                    self.profiles.replace(id, profile.with_shape(shape));
                }
                None => {
                    self.profiles.remove(id);
                }
            }
        }
        Ok(())
    }

    pub fn prune_morph_profiles(&mut self) {
        let objects = &self.objects;
        let frames = self.frame_count();
        self.profiles.retain(|profile| {
            if profile.frame >= frames {
                return false;
            }
            let Some(set) = objects.get(profile.set) else {
                return false;
            };
            set.frame_handle(profile.frame)
                .is_some_and(|frame| frame.index_of(profile.object).is_some())
        });
    }
}
