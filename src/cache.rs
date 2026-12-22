use crate::command::CacheCommand;
use crate::{Code, Error};

pub(crate) fn run(command: CacheCommand) -> Result<String, Error> {
    match command {
        CacheCommand::Clear => clear(),
    }
}

fn clear() -> Result<String, Error> {
    let bytes = grana_image::clear_cache()
        .and_then(|pyramid| grana_pipeline::surface::clear_cache().map(|surface| pyramid + surface))
        .and_then(|derived| grana_net::clear_cache().map(|network| derived + network))
        .map_err(|error| {
            Error::hinted(
                format!("failed to clear the derived cache: {error}"),
                "check the cache directory permissions; run grana doctor",
            )
            .coded(Code::Output)
        })?;
    grana_base::info!(target: "crate::cache", bytes, "cleared the derived cache");
    Ok(format!("cache cleared {}\n", crate::format::bytes(bytes)))
}
