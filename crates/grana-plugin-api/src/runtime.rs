use std::sync::{Arc, OnceLock};

use crate::manifest::Capability;
use crate::pin::Pinned;

#[derive(Clone, Debug, thiserror::Error)]
pub enum Failure {
    #[error("{0}")]
    Refused(String),
    #[error("{0}")]
    Guest(String),
    #[error("{0}")]
    Stopped(String),
    #[error("{0}")]
    Invalid(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasureRow {
    pub id: u64,
    pub frame: u32,
    pub position: [f32; 3],
    pub volume: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotData {
    pub id: u64,
    pub frame: u32,
    pub position: [f32; 3],
    pub radius: f32,
}

pub trait Runtime: Send + Sync {
    fn channel(&self, plugin: &Pinned, values: &[f32], params: &[f32])
    -> Result<Vec<f32>, Failure>;
    fn transform(
        &self,
        plugin: &Pinned,
        spots: &[SpotData],
        params: &[f32],
    ) -> Result<Vec<SpotData>, Failure>;
    fn measure(
        &self,
        plugin: &Pinned,
        rows: &[MeasureRow],
        params: &[f32],
    ) -> Result<Vec<f32>, Failure>;
    fn resolve(
        &self,
        plugin: &Pinned,
        capability: Capability,
        params: &[f32],
    ) -> Result<Vec<f32>, Failure>;
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("the plugin runtime is already installed")]
pub struct Installed;

static INSTALLED: OnceLock<Arc<dyn Runtime>> = OnceLock::new();

pub fn install(runtime: Arc<dyn Runtime>) -> Result<(), Installed> {
    INSTALLED.set(runtime).map_err(|_| Installed)
}

pub fn installed() -> Option<&'static Arc<dyn Runtime>> {
    INSTALLED.get()
}

pub fn resolve(
    plugin: &Pinned,
    capability: Capability,
    params: &[f32],
) -> Result<Vec<f32>, Failure> {
    let runtime = installed()
        .ok_or_else(|| Failure::Refused("the plugin runtime is not installed".to_string()))?;
    runtime.resolve(plugin, capability, params)
}
