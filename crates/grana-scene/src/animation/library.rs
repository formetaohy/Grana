use crate::animation::Timeline;

const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(HASH_PRIME)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    name: String,
    timeline: Timeline,
}

impl Animation {
    pub fn new(name: impl Into<String>, timeline: Timeline) -> Self {
        let name = name.into().trim().to_string();
        assert!(!name.is_empty(), "an animation carries a name of its own");
        Self { name, timeline }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    pub fn timeline_mut(&mut self) -> &mut Timeline {
        &mut self.timeline
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for byte in self.name.bytes() {
            hash = mix(hash, u64::from(byte));
        }
        mix(hash, self.timeline.document())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Animations {
    entries: Vec<Animation>,
    current: usize,
}

impl Default for Animations {
    fn default() -> Self {
        Self::new(Timeline::default())
    }
}

impl Animations {
    pub fn new(timeline: Timeline) -> Self {
        Self {
            entries: vec![Animation::new("Animation 1", timeline)],
            current: 0,
        }
    }

    pub fn from_parts(
        entries: Vec<(String, Timeline)>,
        current: usize,
    ) -> Result<Self, &'static str> {
        if entries.is_empty() {
            return Err("an animation library holds at least one animation");
        }
        if current >= entries.len() {
            return Err("the selected animation lies outside the library");
        }
        let mut animations = Vec::with_capacity(entries.len());
        for (name, timeline) in entries {
            let name = name.trim();
            if name.is_empty() {
                return Err("an animation names no label");
            }
            if animations
                .iter()
                .any(|entry: &Animation| entry.name == name)
            {
                return Err("the animation library names one animation twice");
            }
            animations.push(Animation::new(name, timeline));
        }
        Ok(Self {
            entries: animations,
            current,
        })
    }

    pub fn entries(&self) -> &[Animation] {
        &self.entries
    }

    pub fn animation(&self, index: usize) -> Option<&Animation> {
        self.entries.get(index)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.entries.iter().position(|entry| entry.name == name)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    pub fn current(&self) -> &Timeline {
        &self.entries[self.current].timeline
    }

    pub fn current_mut(&mut self) -> &mut Timeline {
        &mut self.entries[self.current].timeline
    }

    pub fn current_name(&self) -> &str {
        &self.entries[self.current].name
    }

    pub fn select(&mut self, index: usize) -> bool {
        if index >= self.entries.len() || index == self.current {
            return false;
        }
        self.current = index;
        true
    }

    pub fn select_name(&mut self, name: &str) -> bool {
        match self.index_of(name) {
            Some(index) => self.select(index),
            None => false,
        }
    }

    pub fn save(&mut self, name: &str) -> Result<usize, &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("an animation names no label");
        }
        let timeline = self.current().clone();
        match self.index_of(name) {
            Some(index) => {
                self.entries[index].timeline = timeline;
                self.current = index;
                Ok(index)
            }
            None => {
                self.entries.push(Animation::new(name, timeline));
                self.current = self.entries.len() - 1;
                Ok(self.current)
            }
        }
    }

    pub fn remove(&mut self, index: usize) -> bool {
        if self.entries.len() <= 1 || index >= self.entries.len() {
            return false;
        }
        self.entries.remove(index);
        if index < self.current {
            self.current -= 1;
        } else if index == self.current {
            self.current = self.current.min(self.entries.len() - 1);
        }
        true
    }

    pub fn clamped(&self, frames: u32) -> Self {
        Self {
            entries: self
                .entries
                .iter()
                .map(|entry| {
                    Animation::new(entry.name.clone(), entry.timeline.clone().clamped(frames))
                })
                .collect(),
            current: self.current,
        }
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for entry in &self.entries {
            hash = mix(hash, entry.document());
        }
        mix(hash, self.current as u64)
    }
}
