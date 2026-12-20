use std::sync::Arc;

use grana_scene::{ObjectFrame, Scene};
use grana_sync::Cancel;
use grana_volume::{BrickData, BrickRequest, NoData};

use crate::plan::Plan;

pub trait Bricks: Send + Sync {
    fn read(
        &self,
        request: BrickRequest,
        warps: &grana_warp::Warps,
        cancel: &Cancel,
    ) -> Result<BrickData, String>;

    fn empty(
        &self,
        request: BrickRequest,
        warps: &grana_warp::Warps,
    ) -> Result<Option<NoData>, String>;

    fn hollow(&self, _level: usize, _time: u32) -> Option<Vec<u64>> {
        None
    }

    fn save_hollow(&self, _level: usize, _time: u32, _words: &[u64]) {}
}

pub trait Surfaces: Send + Sync {
    fn frame(
        &self,
        scene: &Scene,
        time: u32,
        cancel: &Cancel,
    ) -> Result<Vec<(usize, ObjectFrame)>, grana_i18n::Fault>;

    fn prefetch(&self, _: &Scene, _: u32) {}
}

pub struct Task {
    pub plan: Plan,
    pub scene: Scene,
    pub bricks: Arc<dyn Bricks>,
    pub surfaces: Arc<dyn Surfaces>,
    pub language: grana_i18n::Language,
    pub budget: Option<u64>,
    pub memory: Option<u64>,
    pub jobs: Option<usize>,
}

pub struct NoSurfaces;

impl Surfaces for NoSurfaces {
    fn frame(
        &self,
        _: &Scene,
        _: u32,
        _: &Cancel,
    ) -> Result<Vec<(usize, ObjectFrame)>, grana_i18n::Fault> {
        Ok(Vec::new())
    }
}
