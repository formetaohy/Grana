use crate::Error;
use crate::command::CacheCommand;

pub(crate) fn run(command: CacheCommand) -> Result<String, Error> {
    match command {
        CacheCommand::Clear => clear(),
    }
}

fn clear() -> Result<String, Error> {
    let bytes = grana_image::clear_cache()
        .and_then(|pyramid| grana_pipeline::surface::clear_cache().map(|surface| pyramid + surface))
        .and_then(|derived| grana_net::clear_cache().map(|network| derived + network))
        .map_err(|error| Error::failed(format!("failed to clear the derived cache: {error}")))?;
    grana_log::info!(target: "grana::cache", bytes, "cleared the derived cache");
    Ok(format!(
        "cleared {:.1} MiB\n",
        bytes as f64 / (1024.0 * 1024.0)
    ))
}
