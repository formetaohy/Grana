use glam::Vec2;
use grana_display::{Camera, SurfaceSize};
use grana_ui::Rect;

use crate::stage::Stage;

pub(crate) const GAP: f32 = 8.0;
pub(crate) const COUNT: usize = 4;
const ORTHO: [usize; 3] = [2, 1, 0];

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

    pub fn needs_fit(&self) -> bool {
        self.needs_fit
    }

    pub fn reset_fit(&mut self) {
        self.needs_fit = true;
    }

    pub fn mark_fitted(&mut self) {
        self.needs_fit = false;
    }
}

pub struct Panes {
    panes: Vec<Pane>,
    focus: usize,
    gallery: bool,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            panes: (0..COUNT)
                .map(|index| {
                    Pane::new(match index {
                        0 => None,
                        ortho => Some(ORTHO[ortho - 1]),
                    })
                })
                .collect(),
            focus: 0,
            gallery: false,
        }
    }
}

impl Panes {
    pub const PRIMARY: usize = 0;

    pub fn gallery(&self) -> bool {
        self.gallery
    }

    pub fn set_gallery(&mut self, gallery: bool) {
        self.gallery = gallery;
        if self.focus >= self.active() {
            self.focus = Self::PRIMARY;
        }
    }

    pub fn active(&self) -> usize {
        match self.gallery {
            true => COUNT,
            false => 1,
        }
    }

    pub fn focus(&self) -> usize {
        self.focused()
    }

    pub fn set_focus(&mut self, pane: usize) {
        if pane < self.active() {
            self.focus = pane;
        }
    }

    fn focused(&self) -> usize {
        self.focus.min(self.active() - 1)
    }

    pub fn focused_pane(&self) -> &Pane {
        &self.panes[self.focused()]
    }

    pub fn focused_pane_mut(&mut self) -> &mut Pane {
        let index = self.focused();
        &mut self.panes[index]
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

    pub fn iter_active(&self) -> impl Iterator<Item = (usize, &Pane)> {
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
        for pane in &mut self.panes {
            pane.reset_fit();
        }
    }

    pub fn at(&self, point: Vec2) -> Option<usize> {
        self.iter_active()
            .find(|(_, pane)| pane.stage.contains(point))
            .map(|(index, _)| index)
    }

    pub(crate) fn assign(&mut self, area: Rect) {
        let gallery = self.gallery;
        for (index, pane) in self.panes.iter_mut().enumerate() {
            let viewport = match (gallery, index) {
                (false, Self::PRIMARY) => area,
                (true, 0..=3) => quadrant(area, index),
                _ => Rect::ZERO,
            };
            pane.stage.set_viewport(viewport);
        }
    }
}

fn quadrant(area: Rect, index: usize) -> Rect {
    let half = (area.width() - GAP) * 0.5;
    let tall = (area.height() - GAP) * 0.5;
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
