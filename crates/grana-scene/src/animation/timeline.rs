use grana_display::{APERTURE_LIMIT, CameraState, FOCUS_LIMIT};

use crate::animation::Look;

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
