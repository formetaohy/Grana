use std::path::Path;

use grana_sync::Cancel;

use crate::Error;
use crate::display::Download;
use crate::model::Asset;

pub(crate) fn fetch(
    asset: &Asset,
    target: &Path,
    cancel: &Cancel,
    meter: &mut Download,
) -> Result<(), Error> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Error::storage(format!("`{}`: {error}", parent.display())))?;
    }
    let atomic = grana_file::Atomic::file(target)
        .map_err(|error| Error::storage(format!("`{}`: {error}", target.display())))?;
    let staging = atomic.staging().to_path_buf();
    meter.update(0, asset.length);
    let written = grana_net::Client::shared()
        .download(asset.url, &staging, cancel, &mut |done, total| {
            meter.update(done, total);
        })
        .map_err(|error| match error {
            grana_net::Error::Stopped { .. } => Error::Cancelled,
            error => Error::download(error.to_string()),
        })?;
    if written != asset.length {
        return Err(Error::download(format!(
            "the download holds {written} bytes where {} are published",
            asset.length
        )));
    }
    let raw = crate::integrity::digest(&staging, cancel)?;
    if raw != asset.checksum {
        return Err(Error::Checksum);
    }
    let normalized = crate::archive::normalize(&staging, cancel, &raw)?;
    atomic
        .commit()
        .map_err(|error| Error::storage(format!("`{}`: {error}", target.display())))?;
    if let Err(error) = crate::integrity::record_digest(target, &raw, &normalized) {
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}
