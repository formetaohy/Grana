use glam::Vec2;
use grana_display::{Camera, SurfaceSize};
use grana_ui::Rect;

use crate::stage::Stage;

pub(crate) const GAP: f32 = 8.0;
pub(crate) const COUNT: usize = 4;
const ORTHO: [usize; 3] = [2, 1, 0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Volume,
    Slice,
    Gallery,
}

impl Mode {
    pub(crate) const ALL: [Self; 3] = [Self::Volume, Self::Slice, Self::Gallery];
}

pub struct Pane {
    camera: Camera,
    stage: Stage,
    ortho: Option<usize>,
    needs_fit: bool,
}

impl Pane {
    fn new(ortho: Option<usize>) -> Self {
        Self {
            camera: Camera::new(35.0),
            stage: Stage::new(),
            ortho,
            needs_fit: true,
        }
    }

    pub fn camera(&self) -> &Camera {
        &self.camera
    }

    pub fn camera_mut(&mut self) -> &mut Camera {
        &mut self.camera
    }

    pub fn interact(&mut self) -> (&mut Stage, &mut Camera) {
        (&mut self.stage, &mut self.camera)
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    pub fn stage_mut(&mut self) -> &mut Stage {
        &mut self.stage
    }

    pub fn ortho(&self) -> Option<usize> {
        self.ortho
    }

    fn fit(&mut self, scene: &grana_scene::Scene) {
        if !self.needs_fit {
            return;
        }
        let aspect = self.stage.aspect();
        match self.ortho {
            Some(axis) if self.camera.slice().is_none() => {
                crate::fitting::enter_slice(scene, &mut self.camera, axis, aspect)
            }
            _ => crate::fitting::fit_camera(scene, &mut self.camera, aspect),
        }
        self.mark_fitted();
    }

    pub fn mark_fitted(&mut self) {
        self.needs_fit = false;
    }
}

pub struct Panes {
    panes: [Pane; COUNT],
    focus: usize,
    grid: Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grid {
    Single,
    Pair,
    Quad,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            panes: std::array::from_fn(|index| {
                Pane::new(match index {
                    0 => None,
                    ortho => Some(ORTHO[ortho - 1]),
                })
            }),
            focus: 0,
            grid: Grid::Single,
        }
    }
}

impl Panes {
    pub const PRIMARY: usize = 0;

    pub fn mode(&self) -> Mode {
        if self.gallery() {
            Mode::Gallery
        } else if self.panes[0].camera.slice().is_some() {
            Mode::Slice
        } else {
            Mode::Volume
        }
    }

    pub fn cancel(&mut self) {
        for pane in &mut self.panes {
            pane.stage.cancel();
        }
    }

    pub(crate) fn switch(&mut self, mode: Mode, scene: &grana_scene::Scene) {
        if self.mode() == mode {
            return;
        }
        self.set_gallery(mode == Mode::Gallery);
        self.focus = Self::PRIMARY;
        let primary = self.primary_mut();
        if mode == Mode::Slice {
            crate::fitting::enter_slice(scene, &mut primary.camera, 2, primary.stage.aspect());
        } else if primary.camera.slice().is_some() {
            primary.camera.clear_slice();
        }
        self.reset_fit();
    }

    pub fn gallery(&self) -> bool {
        self.grid != Grid::Single
    }

    pub fn set_gallery(&mut self, gallery: bool) {
        self.cancel();
        self.grid = if gallery { Grid::Quad } else { Grid::Single };
        self.focus = Self::PRIMARY;
    }

    pub fn active(&self) -> usize {
        match self.grid {
            Grid::Single => 1,
            Grid::Pair => 2,
            Grid::Quad => COUNT,
        }
    }

    pub fn focus(&self) -> usize {
        self.focus
    }

    pub fn set_focus(&mut self, pane: usize) {
        assert!(pane < self.active());
        self.focus = pane;
    }

    pub fn focused_pane(&self) -> &Pane {
        &self.panes[self.focus]
    }

    pub fn focused_pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.focus]
    }

    pub fn pane(&self, index: usize) -> &Pane {
        &self.panes[index]
    }

    pub fn pane_mut(&mut self, index: usize) -> &mut Pane {
        &mut self.panes[index]
    }

    pub fn primary_mut(&mut self) -> &mut Pane {
        &mut self.panes[Self::PRIMARY]
    }

    pub fn iter_active(&self) -> impl ExactSizeIterator<Item = (usize, &Pane)> {
        self.panes.iter().take(self.active()).enumerate()
    }

    pub fn iter_active_mut(&mut self) -> impl Iterator<Item = (usize, &mut Pane)> {
        let active = self.active();
        self.panes.iter_mut().take(active).enumerate()
    }

    pub fn laid_out(&self) -> bool {
        self.panes[Self::PRIMARY].stage.laid_out()
    }

    pub fn set_surface(&mut self, size: SurfaceSize) {
        for pane in &mut self.panes {
            pane.stage.set_surface(size);
        }
    }

    pub fn reset_fit(&mut self) {
        self.cancel();
        for pane in &mut self.panes {
            pane.needs_fit = true;
        }
    }

    pub fn at(&self, point: Vec2) -> Option<usize> {
        self.iter_active()
            .find(|(_, pane)| pane.stage.contains(point))
            .map(|(index, _)| index)
    }

    pub(crate) fn layout(&mut self, area: Rect, scene: &grana_scene::Scene) {
        self.arrange(area, scene.dataset.extent().z());
        for (_, pane) in self.iter_active_mut() {
            pane.fit(scene);
        }
    }

    pub fn arrange(&mut self, area: Rect, depth: u32) {
        if self.gallery() {
            let grid = if depth == 1 { Grid::Pair } else { Grid::Quad };
            if grid != self.grid {
                self.grid = grid;
                self.focus = Self::PRIMARY;
                self.reset_fit();
            }
        }
        self.assign(area);
    }

    pub fn assign(&mut self, area: Rect) {
        let active = self.active();
        for (index, pane) in self.panes.iter_mut().enumerate() {
            let viewport = match self.grid {
                _ if index >= active => Rect::ZERO,
                Grid::Single => area,
                Grid::Pair => cell(area, index, 1),
                Grid::Quad => cell(area, index, 2),
            };
            pane.stage.set_viewport(viewport);
        }
    }
}

fn cell(area: Rect, index: usize, rows: usize) -> Rect {
    let half = (area.width() - GAP) * 0.5;
    let tall = (area.height() + GAP) / rows as f32 - GAP;
    let column = index % 2;
    let row = index / 2;
    let min = Vec2::new(
        area.min.x + column as f32 * (half + GAP),
        area.min.y + row as f32 * (tall + GAP),
    );
    Rect::from_min_max(
        min,
        Vec2::new(
            (min.x + half).min(area.max.x),
            (min.y + tall).min(area.max.y),
        ),
    )
}
