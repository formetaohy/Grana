use std::path::PathBuf;
use std::time::Instant;

use grana_sync::Cancel;

mod archive;
mod cache;
mod download;
mod error;
mod integrity;
mod model;

pub use error::Error;
pub use model::Model;

pub fn weights(cancel: &Cancel, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf, Error> {
    let asset = model::asset();
    let path = cache::stored()?;
    let started = Instant::now();
    let ready = integrity::checked(&asset, &path, cancel)?;
    let verify_ms = millis(started);
    if ready {
        grana_log::info!(target: "grana::weight", model = Model::NAME, path = %path.display(), verify_ms, "the model weights are ready");
        return Ok(path);
    }
    grana_log::warn!(
        target: "grana::weight",
        model = Model::NAME,
        licence = "BSD-3-Clause weights; CC-BY-NC training data (non-commercial use only)",
        "downloading the Cellpose-SAM weights: the weights are BSD-3-Clause, but they were trained on CC-BY-NC data, so non-commercial terms govern their use"
    );
    grana_log::info!(target: "grana::weight", model = Model::NAME, "downloading the model weights");
    let started = Instant::now();
    download::fetch(&asset, &path, cancel, progress)?;
    let download_ms = millis(started);
    grana_log::info!(target: "grana::weight", model = Model::NAME, path = %path.display(), verify_ms, download_ms, "the model weights were downloaded");
    Ok(path)
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
