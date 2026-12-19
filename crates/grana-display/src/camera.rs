use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::slice::Slice;

const PITCH_LIMIT: f32 = 1.45;
const ORBIT_SENSITIVITY: f32 = 0.007;
const ZOOM_SENSITIVITY: f32 = 0.15;
const GOLDEN_ANGLE: f32 = 2.399_963_2;
const DISTANCE_LIMIT: f32 = 1.0e7;
pub const APERTURE_LIMIT: f32 = 1.0e4;
pub const FOCUS_LIMIT: f32 = DISTANCE_LIMIT;
pub(crate) const IMAGE_UP: Vec3 = Vec3::NEG_Y;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CameraProjection {
    #[default]
    Perspective,
    Orthographic,
}

impl CameraProjection {
    pub const ALL: [Self; 2] = [Self::Perspective, Self::Orthographic];

    pub fn name(self) -> &'static str {
        match self {
            Self::Perspective => "perspective",
            Self::Orthographic => "orthographic",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Perspective => "Perspective",
            Self::Orthographic => "Orthographic",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Perspective => 0,
            Self::Orthographic => 1,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    pub fn orthographic(self) -> bool {
        matches!(self, Self::Orthographic)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraState {
    pub pivot: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub fov_y: f32,
    pub projection: CameraProjection,
    pub aperture: f32,
    pub focus: f32,
    pub slice: Option<Slice>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    pub origin: [u32; 2],
    pub size: [u32; 2],
    pub frame: [u32; 2],
}

impl Tile {
    pub fn new(origin: [u32; 2], size: [u32; 2], frame: [u32; 2]) -> Self {
        assert!(size[0] > 0 && size[1] > 0, "a tile covers a positive area");
        assert!(
            u64::from(origin[0]) + u64::from(size[0]) <= u64::from(frame[0])
                && u64::from(origin[1]) + u64::from(size[1]) <= u64::from(frame[1]),
            "a tile lies inside its frame"
        );
        Self {
            origin,
            size,
            frame,
        }
    }

    pub fn grid(frame: [u32; 2], side: u32) -> Vec<Self> {
        assert!(side > 0, "a tile grid uses a positive side");
        let mut tiles = Vec::new();
        let mut y = 0;
        while y < frame[1] {
            let mut x = 0;
            while x < frame[0] {
                let size = [(frame[0] - x).min(side), (frame[1] - y).min(side)];
                tiles.push(Self::new([x, y], size, frame));
                x += side;
            }
            y += side;
        }
        tiles
    }
}

#[derive(Clone, Debug)]
pub struct Camera {
    pivot: Vec3,
    yaw: f32,
    pitch: f32,
    distance: f32,
    fov_y: f32,
    projection: CameraProjection,
    aperture: f32,
    focus: f32,
    slice: Option<Slice>,
    tile: Option<Tile>,
}

impl Camera {
    pub fn new(fov_y_degrees: f32) -> Self {
        assert!(
            fov_y_degrees > 1.0 && fov_y_degrees < 179.0,
            "field of view must be a plausible angle"
        );
        Self {
            pivot: Vec3::ZERO,
            yaw: 0.55,
            pitch: 0.32,
            distance: 1.0,
            fov_y: fov_y_degrees.to_radians(),
            projection: CameraProjection::Perspective,
            aperture: 0.0,
            focus: 1.0,
            slice: None,
            tile: None,
        }
    }

    pub fn tile(&self) -> Option<Tile> {
        self.tile
    }

    pub fn tiled(&self, tile: Tile) -> Self {
        let mut camera = self.clone();
        camera.tile = Some(tile);
        camera
    }

    pub fn fov_y(&self) -> f32 {
        self.fov_y
    }

    pub fn pivot(&self) -> Vec3 {
        self.pivot
    }

    pub fn distance(&self) -> f32 {
        self.distance
    }

    pub fn projection(&self) -> CameraProjection {
        self.effective_projection()
    }

    fn effective_projection(&self) -> CameraProjection {
        match self.slice {
            Some(_) => CameraProjection::Orthographic,
            None => self.projection,
        }
    }

    pub fn set_projection(&mut self, projection: CameraProjection) {
        if self.slice.is_none() {
            self.projection = projection;
        }
    }

    pub fn slice(&self) -> Option<Slice> {
        self.slice
    }

    pub fn set_slice(&mut self, slice: Slice) {
        self.slice = Some(slice);
    }

    pub fn clear_slice(&mut self) {
        self.slice = None;
    }

    pub fn fit_slice(&mut self, center: Vec3, half_width: f32, half_height: f32, aspect: f32) {
        assert!(self.slice.is_some(), "a slice view holds a plane frame");
        assert!(aspect > 0.0, "aspect ratio must be positive");
        assert!(
            center.is_finite() && half_width.is_finite() && half_height.is_finite(),
            "a slice view fits a finite plane"
        );
        assert!(
            half_width > 0.0 && half_height > 0.0,
            "a slice view fits a positive plane"
        );
        let reach = half_height.max(half_width / aspect);
        self.pivot = center;
        self.distance = (reach / (self.fov_y * 0.5).tan() * 1.06).max(1.0e-4);
    }

    pub fn place_slice(&mut self, center: Vec3) {
        assert!(self.slice.is_some(), "a slice view holds a plane frame");
        assert!(center.is_finite(), "a slice plane sits at a finite point");
        self.pivot = center;
    }

    pub fn aperture(&self) -> f32 {
        self.aperture
    }

    pub fn set_aperture(&mut self, aperture: f32) {
        assert!(
            aperture.is_finite() && (0.0..=APERTURE_LIMIT).contains(&aperture),
            "an aperture is a bounded length"
        );
        self.aperture = aperture;
    }

    pub fn focus(&self) -> f32 {
        self.focus
    }

    pub fn set_focus(&mut self, focus: f32) {
        assert!(
            focus.is_finite() && focus > 0.0 && focus <= FOCUS_LIMIT,
            "a focus distance is a bounded positive length"
        );
        self.focus = focus;
    }

    pub fn focused(&self) -> bool {
        self.aperture > 0.0 && !self.effective_projection().orthographic()
    }

    pub fn eye(&self) -> Vec3 {
        if let Some(slice) = self.slice {
            return self.pivot + slice.normal() * self.distance;
        }
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        self.pivot
            + Vec3::new(cos_pitch * sin_yaw, -sin_pitch, -cos_pitch * cos_yaw) * self.distance
    }

    pub fn forward(&self) -> Vec3 {
        if let Some(slice) = self.slice {
            return slice.forward();
        }
        (self.pivot - self.eye()).normalize()
    }

    pub fn right(&self) -> Vec3 {
        if let Some(slice) = self.slice {
            return slice.right();
        }
        self.forward().cross(IMAGE_UP).normalize()
    }

    pub fn up(&self) -> Vec3 {
        if let Some(slice) = self.slice {
            return slice.up();
        }
        self.right().cross(self.forward())
    }

    pub fn half_height(&self) -> f32 {
        self.distance * (self.fov_y * 0.5).tan()
    }

    pub fn pixels_per_world(&self, height: u32) -> f32 {
        self.pixels_per_world_at(height.max(1) as f32)
    }

    pub(crate) fn pixels_per_world_at(&self, height: f32) -> f32 {
        let height = match self.tile {
            Some(tile) => height / tile.size[1] as f32 * tile.frame[1] as f32,
            None => height,
        };
        let height = height.max(1.0);
        match self.effective_projection() {
            CameraProjection::Perspective => 0.5 * height / (0.5 * self.fov_y).tan(),
            CameraProjection::Orthographic => height / (2.0 * self.half_height().max(1.0e-6)),
        }
    }

    pub fn world_per_point(&self, height: f32, distance: f32) -> f32 {
        let reach = match self.effective_projection() {
            CameraProjection::Perspective => distance.abs(),
            CameraProjection::Orthographic => 1.0,
        };
        reach.max(1.0e-6) / self.pixels_per_world_at(height)
    }

    pub fn view_projection(&self, aspect: f32, scene_radius: f32) -> Mat4 {
        assert!(aspect > 0.0, "aspect ratio must be positive");
        assert!(scene_radius > 0.0, "scene radius must be positive");
        let aspect = match self.tile {
            Some(tile) => tile.frame[0] as f32 / tile.frame[1].max(1) as f32,
            None => aspect,
        };
        let base = if let Some(slice) = self.slice {
            let half = self.half_height();
            let near = (self.distance - 0.5 * slice.step()).max(1.0e-6);
            let far = self.distance + 0.5 * slice.step();
            let projection =
                Mat4::orthographic_rh(-half * aspect, half * aspect, -half, half, near, far);
            projection * Mat4::look_at_rh(self.eye(), self.pivot, self.up())
        } else {
            let far = self.distance + scene_radius * 4.0;
            let projection = match self.effective_projection() {
                CameraProjection::Perspective => {
                    let near = (self.distance - scene_radius)
                        .max(scene_radius * 0.01)
                        .max(1e-4);
                    Mat4::perspective_rh(self.fov_y, aspect, near, far)
                }
                CameraProjection::Orthographic => {
                    let half = self.half_height();
                    Mat4::orthographic_rh(-half * aspect, half * aspect, -half, half, 0.0, far)
                }
            };
            projection * Mat4::look_at_rh(self.eye(), self.pivot, self.up())
        };
        match self.tile {
            Some(tile) => tile_clip(tile) * base,
            None => base,
        }
    }

    pub fn lens(&self, index: u32, samples: u32) -> Vec2 {
        if !self.focused() {
            return Vec2::ZERO;
        }
        let samples = samples.max(1);
        let radius = self.aperture * ((index as f32 + 0.5) / samples as f32).sqrt();
        let angle = index as f32 * GOLDEN_ANGLE;
        Vec2::new(radius * angle.cos(), radius * angle.sin())
    }

    pub fn ray(&self, ndc: Vec2, aspect: f32) -> Ray {
        assert!(aspect > 0.0, "aspect ratio must be positive");
        let eye = self.eye();
        match self.effective_projection() {
            CameraProjection::Perspective => {
                let projection = self.view_projection(aspect, self.distance.max(1.0e-4));
                let clipped = projection.inverse() * Vec4::new(ndc.x, ndc.y, 1.0, 1.0);
                Ray {
                    origin: eye,
                    direction: (clipped.truncate() / clipped.w - eye).normalize(),
                }
            }
            CameraProjection::Orthographic => {
                let half = self.half_height();
                Ray {
                    origin: eye
                        + self.right() * (ndc.x * half * aspect)
                        + self.up() * (ndc.y * half),
                    direction: self.forward(),
                }
            }
        }
    }

    pub fn fit(&mut self, world_size: Vec3, aspect: f32) {
        if self.slice.is_some() {
            return;
        }
        assert!(world_size.length() > 0.0, "world size must be positive");
        assert!(aspect > 0.0, "aspect ratio must be positive");
        let half = 0.5 * world_size;
        let tan_vertical = (self.fov_y * 0.5).tan();
        let tan_horizontal = tan_vertical * aspect;
        let right = self.right();
        let up = self.up();
        let forward = self.forward();
        let mut distance: f32 = 0.0;
        for index in 0..8u32 {
            let corner = Vec3::new(
                if index & 1 == 0 { -half.x } else { half.x },
                if index & 2 == 0 { -half.y } else { half.y },
                if index & 4 == 0 { -half.z } else { half.z },
            );
            let depth = corner.dot(forward);
            let horizontal = corner.dot(right).abs() / tan_horizontal;
            let vertical = corner.dot(up).abs() / tan_vertical;
            distance = distance.max(horizontal.max(vertical) - depth);
        }
        self.pivot = Vec3::ZERO;
        self.distance = distance * 1.06;
        self.focus = self.distance;
    }

    pub fn orbit(&mut self, delta: Vec2) {
        if self.slice.is_some() {
            return;
        }
        self.yaw -= delta.x * ORBIT_SENSITIVITY;
        self.pitch = (self.pitch + delta.y * ORBIT_SENSITIVITY).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    pub fn pan(&mut self, delta: Vec2, viewport_height: f32) {
        let scale = 2.0 * self.half_height() / viewport_height.max(1.0);
        self.pivot += (self.right() * -delta.x + self.up() * delta.y) * scale;
    }

    pub fn zoom(&mut self, scroll: f32) {
        self.distance =
            (self.distance * (1.0 - scroll * ZOOM_SENSITIVITY)).clamp(1e-4, DISTANCE_LIMIT);
    }

    pub fn focus_at_pivot(&mut self) {
        self.focus = self.distance;
    }

    pub fn clamp_focus(&mut self, half: Vec3) {
        let clamped = self.pivot.clamp(-half, half);
        match self.slice {
            Some(slice) => {
                let normal = slice.normal();
                self.pivot = clamped + normal * normal.dot(self.pivot - clamped);
            }
            None => self.pivot = clamped,
        }
    }

    pub fn digest(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let state = self.state();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        state.pivot.map(f32::to_bits).hash(&mut hasher);
        state.yaw.to_bits().hash(&mut hasher);
        state.pitch.to_bits().hash(&mut hasher);
        state.distance.to_bits().hash(&mut hasher);
        state.fov_y.to_bits().hash(&mut hasher);
        state.projection.index().hash(&mut hasher);
        state.aperture.to_bits().hash(&mut hasher);
        state.focus.to_bits().hash(&mut hasher);
        state.slice.is_some().hash(&mut hasher);
        if let Some(slice) = state.slice {
            slice.axis().hash(&mut hasher);
            slice.right().to_array().map(f32::to_bits).hash(&mut hasher);
            slice.up().to_array().map(f32::to_bits).hash(&mut hasher);
            slice.step().to_bits().hash(&mut hasher);
        }
        match self.tile {
            Some(tile) => {
                true.hash(&mut hasher);
                tile.origin.hash(&mut hasher);
                tile.size.hash(&mut hasher);
                tile.frame.hash(&mut hasher);
            }
            None => false.hash(&mut hasher),
        }
        hasher.finish()
    }

    pub fn state(&self) -> CameraState {
        CameraState {
            pivot: self.pivot.to_array(),
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
            fov_y: self.fov_y,
            projection: self.projection,
            aperture: self.aperture,
            focus: self.focus,
            slice: self.slice,
        }
    }

    fn plausible(state: &CameraState) -> bool {
        state.pivot.iter().all(|value| value.is_finite())
            && state.yaw.is_finite()
            && state.pitch.is_finite()
            && (-PITCH_LIMIT..=PITCH_LIMIT).contains(&state.pitch)
            && state.distance.is_finite()
            && state.distance > 0.0
            && state.fov_y > 1.0f32.to_radians()
            && state.fov_y < 179.0f32.to_radians()
            && state.aperture.is_finite()
            && (0.0..=APERTURE_LIMIT).contains(&state.aperture)
            && state.focus.is_finite()
            && state.focus > 0.0
            && state.focus <= FOCUS_LIMIT
    }

    pub fn try_restore(&mut self, state: CameraState) -> Result<(), String> {
        if !Self::plausible(&state) {
            return Err("a camera state describes a plausible view".to_string());
        }
        self.restore(state);
        Ok(())
    }

    pub fn restore(&mut self, state: CameraState) {
        assert!(
            Self::plausible(&state),
            "a camera state describes a plausible view"
        );
        let CameraState {
            pivot,
            yaw,
            pitch,
            distance,
            fov_y,
            projection,
            aperture,
            focus,
            slice,
        } = state;
        self.pivot = Vec3::from(pivot);
        self.yaw = yaw;
        self.pitch = pitch;
        self.distance = distance;
        self.fov_y = fov_y;
        self.projection = projection;
        self.aperture = aperture;
        self.focus = focus;
        self.slice = slice;
    }
}

fn tile_clip(tile: Tile) -> Mat4 {
    let frame_x = tile.frame[0] as f32;
    let frame_y = tile.frame[1] as f32;
    let scale_x = tile.size[0] as f32 / frame_x;
    let scale_y = tile.size[1] as f32 / frame_y;
    let center_x = (2.0 * tile.origin[0] as f32 + tile.size[0] as f32) / frame_x - 1.0;
    let center_y = 1.0 - (2.0 * tile.origin[1] as f32 + tile.size[1] as f32) / frame_y;
    Mat4::from_cols_array(&[
        scale_x.recip(),
        0.0,
        0.0,
        0.0, //
        0.0,
        scale_y.recip(),
        0.0,
        0.0, //
        0.0,
        0.0,
        1.0,
        0.0, //
        -center_x / scale_x,
        -center_y / scale_y,
        0.0,
        1.0,
    ])
}
