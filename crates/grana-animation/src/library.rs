use crate::Timeline;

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

#[cfg(test)]
mod tests {
    use super::*;

    fn timeline(yaw: f32) -> Timeline {
        let mut timeline = Timeline::new(30, 4.0);
        timeline.insert(crate::Keyframe {
            at: 0.0,
            time: 0,
            camera: grana_display::CameraState {
                pivot: [0.0; 3],
                yaw,
                pitch: 0.0,
                distance: 10.0,
                fov_y: 50.0f32.to_radians(),
                projection: grana_display::CameraProjection::Perspective,
                aperture: 0.0,
                focus: 10.0,
                slice: None,
            },
            look: crate::Look::empty(),
        });
        timeline
    }

    #[test]
    fn saving_under_a_new_name_keeps_the_previous_animation_and_selects_the_copy() {
        let mut library = Animations::new(timeline(0.2));
        let saved = library.save("Orbit").expect("a named animation is saved");
        assert_eq!(saved, 1);
        assert_eq!(library.len(), 2);
        assert_eq!(library.current_name(), "Orbit");
        library.current_mut().set_fps(60);
        library.select(0);
        assert_eq!(library.current().fps(), 30);
        assert_eq!(library.animation(1).expect("saved").timeline().fps(), 60);
    }

    #[test]
    fn saving_an_existing_name_overwrites_it_and_selects_it() {
        let mut library = Animations::new(timeline(0.2));
        library.save("Zoom").expect("saved");
        library.current_mut().set_duration(8.0);
        library.select(0);
        library.current_mut().set_duration(6.0);
        library.save("Zoom").expect("overwritten");
        assert_eq!(library.current_name(), "Zoom");
        assert_eq!(library.len(), 2);
        assert_eq!(library.current().duration(), 6.0);
    }

    #[test]
    fn removing_the_current_animation_selects_a_neighbour_and_keeps_one_animation() {
        let mut library = Animations::new(timeline(0.0));
        library.save("Second").expect("saved");
        library.save("Third").expect("saved");
        assert!(library.remove(2));
        assert_eq!(library.current_name(), "Second");
        assert!(library.remove(1));
        assert_eq!(library.current_index(), 0);
        assert!(!library.remove(0), "the library always keeps an animation");
    }

    #[test]
    fn restored_parts_reject_duplicates_and_a_missing_selection() {
        assert!(
            Animations::from_parts(
                vec![
                    ("Orbit".to_string(), Timeline::default()),
                    ("Orbit".to_string(), Timeline::default()),
                ],
                0,
            )
            .is_err()
        );
        assert!(
            Animations::from_parts(vec![("Orbit".to_string(), Timeline::default())], 1).is_err()
        );
    }
}
