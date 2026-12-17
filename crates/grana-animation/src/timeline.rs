use grana_display::{APERTURE_LIMIT, CameraState, FOCUS_LIMIT};

use crate::Look;

const KEY_EPSILON: f32 = 1.0e-3;
const MAX_FPS: u32 = 240;
const MAX_DURATION: f32 = 3600.0;
const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Clone, Debug, PartialEq)]
pub struct Keyframe {
    pub at: f32,
    pub time: u32,
    pub camera: CameraState,
    pub look: Look,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub time: u32,
    pub camera: CameraState,
    pub look: Look,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    fps: u32,
    duration: f32,
    keys: Vec<Keyframe>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self::new(30, 10.0)
    }
}

impl Timeline {
    pub const MAX_FPS: u32 = MAX_FPS;
    pub const MAX_DURATION: f32 = MAX_DURATION;

    pub fn new(fps: u32, duration: f32) -> Self {
        assert!(
            (1..=MAX_FPS).contains(&fps),
            "a movie plays one to {MAX_FPS} frames per second"
        );
        assert!(
            duration.is_finite() && duration > 0.0 && duration <= MAX_DURATION,
            "a movie lasts a positive moment of at most {MAX_DURATION} seconds"
        );
        Self {
            fps,
            duration,
            keys: Vec::new(),
        }
    }

    pub fn from_parts(fps: u32, duration: f32, keys: Vec<Keyframe>) -> Result<Self, &'static str> {
        if !(1..=MAX_FPS).contains(&fps) {
            return Err("the timeline declares an impossible frame rate");
        }
        if !duration.is_finite() || duration <= 0.0 || duration > MAX_DURATION {
            return Err("the timeline declares an impossible duration");
        }
        for key in &keys {
            if !key.at.is_finite() || !(0.0..=MAX_DURATION).contains(&key.at) {
                return Err("a keyframe lies outside the timeline");
            }
            if !plausible_camera(&key.camera) {
                return Err("a keyframe describes a view outside its domain");
            }
        }
        if keys.windows(2).any(|pair| pair[0].at >= pair[1].at) {
            return Err("the keyframes are not sorted along the timeline");
        }
        Ok(Self {
            fps,
            duration,
            keys,
        })
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn set_fps(&mut self, fps: u32) {
        assert!(
            (1..=MAX_FPS).contains(&fps),
            "a movie plays one to {MAX_FPS} frames per second"
        );
        self.fps = fps;
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn set_duration(&mut self, duration: f32) {
        assert!(
            duration.is_finite() && duration > 0.0 && duration <= MAX_DURATION,
            "a movie lasts a positive moment of at most {MAX_DURATION} seconds"
        );
        self.duration = duration;
    }

    pub fn keys(&self) -> &[Keyframe] {
        &self.keys
    }

    pub fn key(&self, index: usize) -> Option<&Keyframe> {
        self.keys.get(index)
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn frames(&self) -> u32 {
        (self.duration * self.fps as f32).round().max(1.0) as u32
    }

    pub fn insert(&mut self, key: Keyframe) -> usize {
        assert!(
            key.at.is_finite() && (0.0..=MAX_DURATION).contains(&key.at),
            "a keyframe lies on the timeline"
        );
        assert!(
            plausible_camera(&key.camera),
            "a keyframe describes a plausible view"
        );
        let index = self
            .keys
            .partition_point(|other| other.at < key.at - KEY_EPSILON);
        match self.keys.get_mut(index) {
            Some(existing) if (existing.at - key.at).abs() <= KEY_EPSILON => {
                let at = existing.at;
                *existing = Keyframe { at, ..key };
            }
            _ => self.keys.insert(index, key),
        }
        index
    }

    pub fn remove(&mut self, index: usize) -> Option<Keyframe> {
        (index < self.keys.len()).then(|| self.keys.remove(index))
    }

    pub fn clamped(self, frames: u32) -> Self {
        assert!(frames > 0, "a timeline spans at least one frame");
        let last = frames - 1;
        let keys = self
            .keys
            .into_iter()
            .map(|key| Keyframe {
                time: key.time.min(last),
                ..key
            })
            .collect();
        Self { keys, ..self }
    }

    pub fn clear(&mut self) {
        self.keys.clear();
    }

    pub fn sample(&self, at: f32) -> Option<Sample> {
        assert!(at.is_finite(), "a playhead marks a finite moment");
        let first = self.keys.first()?;
        let last = self.keys.last()?;
        if at <= first.at {
            return Some(held(first));
        }
        if at >= last.at {
            return Some(held(last));
        }
        let index = self.keys.partition_point(|key| key.at <= at);
        Some(blended(&self.keys[index - 1], &self.keys[index], at))
    }

    pub fn sample_frame(&self, index: u32) -> Option<Sample> {
        if index >= self.frames() {
            return None;
        }
        self.sample(index as f32 / self.fps as f32)
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        hash = mix(hash, u64::from(self.fps));
        hash = mix(hash, u64::from(self.duration.to_bits()));
        for key in &self.keys {
            hash = mix(hash, u64::from(key.at.to_bits()));
            hash = mix(hash, u64::from(key.time));
            for value in key.camera.pivot {
                hash = mix(hash, u64::from(value.to_bits()));
            }
            hash = mix(hash, u64::from(key.camera.yaw.to_bits()));
            hash = mix(hash, u64::from(key.camera.pitch.to_bits()));
            hash = mix(hash, u64::from(key.camera.distance.to_bits()));
            hash = mix(hash, u64::from(key.camera.fov_y.to_bits()));
            hash = mix(hash, key.camera.projection.index() as u64);
            hash = mix(hash, u64::from(key.camera.aperture.to_bits()));
            hash = mix(hash, u64::from(key.camera.focus.to_bits()));
            match key.camera.slice {
                Some(slice) => {
                    hash = mix(hash, 1);
                    hash = mix(hash, slice.axis() as u64);
                    for value in slice.right().to_array() {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                    for value in slice.up().to_array() {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                    hash = mix(hash, u64::from(slice.step().to_bits()));
                }
                None => hash = mix(hash, 0),
            }
            key.look.hash_into(|value| hash = mix(hash, value));
        }
        hash
    }
}

fn held(key: &Keyframe) -> Sample {
    Sample {
        time: key.time,
        camera: key.camera,
        look: key.look.clone(),
    }
}

fn blended(from: &Keyframe, to: &Keyframe, at: f32) -> Sample {
    let span = to.at - from.at;
    assert!(span > 0.0, "a blended segment spans a positive moment");
    let t = ((at - from.at) / span).clamp(0.0, 1.0);
    let eased = t * t * (3.0 - 2.0 * t);
    let lerp = |start: f32, end: f32| -> f32 {
        (f64::from(start) + (f64::from(end) - f64::from(start)) * f64::from(eased)) as f32
    };
    let orbit = |start: f32, end: f32| -> f32 {
        let turn = std::f64::consts::TAU;
        let delta = (f64::from(end) - f64::from(start) + turn / 2.0).rem_euclid(turn) - turn / 2.0;
        (f64::from(start) + delta * f64::from(eased)) as f32
    };
    let camera = CameraState {
        pivot: [
            lerp(from.camera.pivot[0], to.camera.pivot[0]),
            lerp(from.camera.pivot[1], to.camera.pivot[1]),
            lerp(from.camera.pivot[2], to.camera.pivot[2]),
        ],
        yaw: orbit(from.camera.yaw, to.camera.yaw),
        pitch: lerp(from.camera.pitch, to.camera.pitch),
        distance: lerp(from.camera.distance, to.camera.distance),
        fov_y: lerp(from.camera.fov_y, to.camera.fov_y),
        projection: if eased < 0.5 {
            from.camera.projection
        } else {
            to.camera.projection
        },
        aperture: lerp(from.camera.aperture, to.camera.aperture),
        focus: lerp(from.camera.focus, to.camera.focus),
        slice: match (from.camera.slice, to.camera.slice) {
            (Some(start), Some(end)) if start.axis() == end.axis() => {
                let frame = grana_display::Slice::frame(start.right(), start.up())
                    .normalize()
                    .slerp(
                        grana_display::Slice::frame(end.right(), end.up()).normalize(),
                        eased,
                    );
                let right = frame.mul_vec3(glam::Vec3::X).normalize();
                let up = frame.mul_vec3(glam::Vec3::Y).normalize();
                Some(grana_display::Slice::new(
                    start.axis(),
                    right.to_array(),
                    up.to_array(),
                    lerp(start.step(), end.step()),
                ))
            }
            (start, end) => {
                if eased < 0.5 {
                    start
                } else {
                    end
                }
            }
        },
    };
    let time = lerp(from.time as f32, to.time as f32)
        .round()
        .clamp(from.time.min(to.time) as f32, from.time.max(to.time) as f32) as u32;
    Sample {
        time,
        camera,
        look: Look::blended(&from.look, &to.look, eased),
    }
}

fn plausible_camera(camera: &CameraState) -> bool {
    camera.pivot.iter().all(|value| value.is_finite())
        && camera.yaw.is_finite()
        && camera.pitch.is_finite()
        && camera.distance.is_finite()
        && camera.distance > 0.0
        && camera.fov_y > 1.0f32.to_radians()
        && camera.fov_y < 179.0f32.to_radians()
        && camera.aperture.is_finite()
        && (0.0..=APERTURE_LIMIT).contains(&camera.aperture)
        && camera.focus.is_finite()
        && camera.focus > 0.0
        && camera.focus <= FOCUS_LIMIT
}

fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(HASH_PRIME)
}

#[cfg(test)]
mod tests {
    use super::*;
    use grana_display::{CameraProjection, Slice};

    fn camera(yaw: f32) -> CameraState {
        CameraState {
            pivot: [0.0; 3],
            yaw,
            pitch: 0.0,
            distance: 10.0,
            fov_y: 50.0f32.to_radians(),
            projection: CameraProjection::Perspective,
            aperture: 0.0,
            focus: 10.0,
            slice: None,
        }
    }

    fn key(at: f32, camera: CameraState) -> Keyframe {
        Keyframe {
            at,
            time: 0,
            camera,
            look: Look::empty(),
        }
    }

    fn timeline(from: Keyframe, to: Keyframe) -> Timeline {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(from);
        timeline.insert(to);
        timeline
    }

    #[test]
    fn yaw_interpolates_the_shorter_arc_across_the_wrap() {
        let before = key(0.0, camera(2.9));
        let after = key(1.0, camera(-2.9));
        let timeline = timeline(before, after);
        let sample = timeline.sample(0.5).expect("a midpoint sample exists");
        assert!(
            sample.camera.yaw.abs() > 2.8,
            "the midpoint yaw {} rounds the wrap instead of sweeping the long arc",
            sample.camera.yaw
        );
        assert!(
            sample.camera.yaw > 0.0,
            "the arc direction matches the shortest path"
        );
    }

    #[test]
    fn yaw_without_a_wrap_interpolates_directly() {
        let before = key(0.0, camera(0.0));
        let after = key(1.0, camera(1.0));
        let timeline = timeline(before, after);
        let sample = timeline.sample(0.5).expect("a midpoint sample exists");
        assert!((sample.camera.yaw - 0.5).abs() < 1.0e-5);
    }

    fn positions(timeline: &Timeline) -> Vec<f32> {
        timeline.keys().iter().map(|key| key.at).collect()
    }

    #[test]
    fn a_key_inserted_within_epsilon_replaces_the_key_behind_it() {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(key(1.0, camera(0.0)));
        let index = timeline.insert(key(1.0 - 0.0005, camera(1.0)));
        assert_eq!(timeline.keys().len(), 1);
        assert_eq!(index, 0);
        let held = timeline.key(0).expect("the replaced key remains");
        assert_eq!(held.at, 1.0);
        assert!((held.camera.yaw - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn a_key_inserted_within_epsilon_replaces_the_key_ahead_of_it() {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(key(1.0, camera(0.0)));
        let index = timeline.insert(key(1.0 + 0.0005, camera(1.0)));
        assert_eq!(timeline.keys().len(), 1);
        assert_eq!(index, 0);
        let held = timeline.key(0).expect("the replaced key remains");
        assert_eq!(held.at, 1.0);
        assert!((held.camera.yaw - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn a_replacement_above_keeps_the_spacing_with_the_next_key() {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(key(1.0, camera(0.0)));
        timeline.insert(key(1.0015, camera(0.0)));
        timeline.insert(key(1.0006, camera(1.0)));
        assert_eq!(
            positions(&timeline),
            vec![1.0, 1.0015],
            "the keys stay exactly epsilon apart with no sub-epsilon pair"
        );
        assert!(
            timeline
                .keys()
                .windows(2)
                .all(|pair| pair[0].at < pair[1].at),
            "the keys remain sorted"
        );
    }

    #[test]
    fn a_replacement_below_keeps_the_spacing_with_the_previous_key() {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(key(1.0, camera(0.0)));
        timeline.insert(key(1.0015, camera(0.0)));
        timeline.insert(key(1.0009, camera(1.0)));
        assert_eq!(
            positions(&timeline),
            vec![1.0, 1.0015],
            "the keys stay exactly epsilon apart with no sub-epsilon pair"
        );
    }

    #[test]
    fn a_key_outside_epsilon_inserts_its_own_position() {
        let mut timeline = Timeline::new(30, 10.0);
        timeline.insert(key(1.0, camera(0.0)));
        let index = timeline.insert(key(1.0 + 0.0011, camera(1.0)));
        assert_eq!(timeline.keys().len(), 2);
        assert_eq!(index, 1);
    }

    #[test]
    fn looks_interpolate_channels_and_object_sets() {
        let from = crate::Look::new(
            vec![
                crate::ChannelLook::new(true, 0.0),
                crate::ChannelLook::new(true, 1.0),
            ],
            vec![
                crate::SetLook::checked("b", true, 0.0).expect("a set look"),
                crate::SetLook::checked("a", true, 1.0).expect("a set look"),
            ],
        )
        .expect("a look");
        let to = crate::Look::new(
            vec![
                crate::ChannelLook::new(false, 1.0),
                crate::ChannelLook::new(false, 0.0),
            ],
            vec![
                crate::SetLook::checked("a", false, 0.0).expect("a set look"),
                crate::SetLook::checked("b", false, 1.0).expect("a set look"),
            ],
        )
        .expect("a look");
        let timeline = timeline(
            Keyframe {
                at: 0.0,
                time: 0,
                camera: camera(0.0),
                look: from,
            },
            Keyframe {
                at: 1.0,
                time: 0,
                camera: camera(0.0),
                look: to,
            },
        );
        let sample = timeline.sample(0.5).expect("a midpoint sample exists");
        assert_eq!(sample.look.channels().len(), 2);
        assert!(!sample.look.channels()[0].enabled());
        assert!((sample.look.channels()[0].opacity() - 0.5).abs() < 1.0e-6);
        assert!((sample.look.channels()[1].opacity() - 0.5).abs() < 1.0e-6);
        assert_eq!(sample.look.sets().len(), 2);
        assert_eq!(sample.look.sets()[0].key(), "a");
        assert!(!sample.look.sets()[0].visible());
        assert!((sample.look.sets()[0].opacity() - 0.5).abs() < 1.0e-6);
        assert_eq!(sample.look.sets()[1].key(), "b");
        assert!((sample.look.sets()[1].opacity() - 0.5).abs() < 1.0e-6);
    }

    #[test]
    fn keyframe_looks_change_the_timeline_digest() {
        let plain = timeline(key(0.0, camera(0.0)), key(1.0, camera(0.0)));
        let mut with_look = timeline(key(0.0, camera(0.0)), key(1.0, camera(0.0)));
        with_look.insert(Keyframe {
            at: 0.0,
            time: 0,
            camera: camera(0.0),
            look: crate::Look::new(vec![crate::ChannelLook::new(true, 0.5)], Vec::new())
                .expect("a look"),
        });
        assert_ne!(plain.document(), with_look.document());
        let mut with_tone = timeline(key(0.0, camera(0.0)), key(1.0, camera(0.0)));
        with_tone.insert(Keyframe {
            at: 0.0,
            time: 0,
            camera: camera(0.0),
            look: crate::Look::complete(
                Vec::new(),
                Vec::new(),
                Some(2.0),
                Some(grana_volume::Clip::new([0.0, 0.0, 1.0].into(), 1.0)),
            )
            .expect("a look"),
        });
        assert_ne!(plain.document(), with_tone.document());
    }

    #[test]
    fn looks_interpolate_presentation_tones_and_clip() {
        use grana_volume::{Clip, Intensity};
        let from = crate::Look::complete(
            vec![
                crate::ChannelLook::toned(true, 0.0, 1.0, Intensity::new(0.0, 100.0))
                    .expect("a channel look"),
            ],
            Vec::new(),
            Some(1.0),
            Some(Clip::new([1.0, 0.0, 0.0].into(), 0.0)),
        )
        .expect("a look");
        let to = crate::Look::complete(
            vec![
                crate::ChannelLook::toned(true, 1.0, 2.0, Intensity::new(100.0, 300.0))
                    .expect("a channel look"),
            ],
            Vec::new(),
            Some(3.0),
            Some(Clip::new([0.0, 1.0, 0.0].into(), 10.0)),
        )
        .expect("a look");
        let timeline = timeline(
            Keyframe {
                at: 0.0,
                time: 0,
                camera: camera(0.0),
                look: from,
            },
            Keyframe {
                at: 1.0,
                time: 0,
                camera: camera(0.0),
                look: to,
            },
        );
        let sample = timeline.sample(0.5).expect("a midpoint sample exists");
        let channel = sample.look.channels()[0];
        assert!((channel.gamma().expect("the gamma interpolates") - 1.5).abs() < 1.0e-6);
        let window = channel.window().expect("the window interpolates");
        assert!((window.min() - 50.0).abs() < 1.0e-4 && (window.max() - 200.0).abs() < 1.0e-4);
        assert!((sample.look.exposure().expect("the exposure interpolates") - 2.0).abs() < 1.0e-6);
        let clip = sample.look.clip().expect("the clip interpolates");
        let diagonal = std::f32::consts::FRAC_1_SQRT_2;
        assert!(clip.enabled());
        assert!((clip.offset() - 5.0).abs() < 1.0e-5);
        assert!(
            (clip.normal().x - diagonal).abs() < 1.0e-4
                && (clip.normal().y - diagonal).abs() < 1.0e-4
                && clip.normal().z.abs() < 1.0e-4,
            "the clip normal sphere-interpolates to the diagonal: {:?}",
            clip.normal()
        );
    }

    #[test]
    fn clip_activity_switches_at_the_midpoint() {
        use grana_volume::Clip;
        let from = crate::Look::complete(Vec::new(), Vec::new(), None, Some(Clip::none()))
            .expect("a look");
        let to = crate::Look::complete(
            Vec::new(),
            Vec::new(),
            None,
            Some(Clip::new([0.0, 0.0, 1.0].into(), 4.0)),
        )
        .expect("a look");
        let timeline = timeline(
            Keyframe {
                at: 0.0,
                time: 0,
                camera: camera(0.0),
                look: from,
            },
            Keyframe {
                at: 1.0,
                time: 0,
                camera: camera(0.0),
                look: to,
            },
        );
        let before = timeline.sample(0.25).expect("a quarter sample exists");
        assert!(
            !before.look.clip().expect("the clip look exists").enabled(),
            "the clip stays disabled before the midpoint"
        );
        let after = timeline
            .sample(0.75)
            .expect("a three-quarter sample exists");
        assert!(
            after.look.clip().expect("the clip look exists").enabled(),
            "the clip turns on after the midpoint"
        );
    }

    #[test]
    fn looks_reject_duplicate_sets_and_invalid_opacity() {
        assert!(
            crate::ChannelLook::checked(true, 1.5).is_err()
                && crate::ChannelLook::checked(true, f32::NAN).is_err()
        );
        assert!(
            crate::SetLook::checked("a", true, 0.5).is_ok()
                && crate::SetLook::checked(" ", true, 0.5).is_err()
                && crate::SetLook::checked("a", true, -0.1).is_err()
        );
        let duplicate = crate::Look::new(
            Vec::new(),
            vec![
                crate::SetLook::checked("a", true, 0.5).expect("a set look"),
                crate::SetLook::checked("a", false, 0.5).expect("a set look"),
            ],
        );
        assert!(duplicate.is_err());
    }

    #[test]
    fn slice_frames_rotate_between_keyframes() {
        let axis = 2usize;
        let start = Slice::new(axis, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0);
        let end = Slice::new(axis, [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], 1.0);
        let mut first = camera(0.0);
        first.slice = Some(start);
        let mut second = camera(0.0);
        second.slice = Some(end);
        let timeline = timeline(key(0.0, first), key(1.0, second));
        let sample = timeline.sample(0.5).expect("a midpoint sample exists");
        let slice = sample.camera.slice.expect("the midpoint carries a slice");
        let diagonal = std::f32::consts::FRAC_1_SQRT_2;
        assert!(
            (slice.right().x - diagonal).abs() < 1.0e-3
                && (slice.right().y - diagonal).abs() < 1.0e-3,
            "the midpoint frame rotates halfway: right = {:?}",
            slice.right()
        );
        assert!(
            (slice.normal().z - 1.0).abs() < 1.0e-3,
            "the interpolated frame preserves the slicing normal"
        );
    }
}
