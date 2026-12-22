use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

use grana_base::sync::{Cancel, Mutex};

mod archive;
mod cache;
mod display;
mod download;
mod error;
mod integrity;
mod model;

pub use error::Error;
pub use model::Model;

fn serial() -> &'static Mutex<()> {
    static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
    SERIAL.get_or_init(|| Mutex::new(()))
}

pub fn weights(cancel: &Cancel) -> Result<PathBuf, Error> {
    let _held = serial().lock_or_reset(|_| ());
    let asset = model::asset();
    let path = cache::stored()?;
    let started = Instant::now();
    let ready = integrity::checked(&asset, &path, cancel)?;
    let verify_ms = millis(started);
    if ready {
        grana_base::info!(target: "grana::weight", model = Model::NAME, path = %path.display(), verify_ms, "the model weights are ready");
        return Ok(path);
    }
    grana_base::warn!(
        target: "grana::weight",
        model = Model::NAME,
        licence = "BSD-3-Clause weights; CC-BY-NC training data (non-commercial use only)",
        "downloading the Cellpose-SAM weights: the weights are BSD-3-Clause, but they were trained on CC-BY-NC data, so non-commercial terms govern their use"
    );
    grana_base::info!(target: "grana::weight", model = Model::NAME, "downloading the model weights");
    let mut meter = display::Download::new(asset.length);
    let started = Instant::now();
    download::fetch(&asset, &path, cancel, &mut meter)?;
    meter.finish(&path);
    let download_ms = millis(started);
    grana_base::info!(target: "grana::weight", model = Model::NAME, path = %path.display(), verify_ms, download_ms, "the model weights were downloaded");
    Ok(path)
}

fn millis(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
