use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use grana_scene::{ObjectFrame, Scene};
use grana_volume::{BrickData, BrickRequest, NoData};

use crate::plan::Plan;

pub trait Bricks: Send + Sync {
    fn read(&self, request: BrickRequest, warps: &grana_warp::Warps) -> Result<BrickData, String>;

    fn empty(
        &self,
        request: BrickRequest,
        warps: &grana_warp::Warps,
    ) -> Result<Option<NoData>, String>;
}

pub trait Surfaces: Send + Sync {
    fn frame(
        &self,
        scene: &Scene,
        time: u32,
        cancel: &AtomicBool,
    ) -> Result<Vec<(usize, ObjectFrame)>, grana_i18n::Fault>;

    fn prefetch(&self, _: &Scene, _: u32) {}
}

pub struct Task {
    pub plan: Plan,
    pub scene: Scene,
    pub bricks: Arc<dyn Bricks>,
    pub surfaces: Arc<dyn Surfaces>,
    pub language: grana_i18n::Language,
}

pub struct NoSurfaces;

impl Surfaces for NoSurfaces {
    fn frame(
        &self,
        _: &Scene,
        _: u32,
        _: &AtomicBool,
    ) -> Result<Vec<(usize, ObjectFrame)>, grana_i18n::Fault> {
        Ok(Vec::new())
    }
}
