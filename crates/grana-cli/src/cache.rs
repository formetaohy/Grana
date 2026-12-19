use serde::Serialize;

use crate::Error;
use crate::command::CacheCommand;
use crate::output::Reply;

#[derive(Serialize)]
struct CacheResult {
    bytes: u64,
}

pub(crate) fn run(command: CacheCommand) -> Result<Reply, Error> {
    match command {
        CacheCommand::Clear => clear(),
    }
}

fn clear() -> Result<Reply, Error> {
    let bytes = grana_image::clear_cache()
        .and_then(|pyramid| grana_pipeline::surface::clear_cache().map(|surface| pyramid + surface))
        .map_err(|error| Error::failed(format!("failed to clear the derived cache: {error}")))?;
    grana_log::info!(target: "grana::cache", bytes, "cleared the derived cache");
    let text = format!("cleared {:.1} MiB\n", bytes as f64 / (1024.0 * 1024.0));
    Reply::new(text, CacheResult { bytes })
}
