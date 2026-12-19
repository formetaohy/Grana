use std::path::PathBuf;

use serde::Serialize;

use crate::Error;
use crate::command::{ConfigCommand, PluginCommand, S3Command};

fn number(value: f32) -> String {
    value.to_string()
}

#[derive(Serialize)]
struct ChannelSummary {
    index: usize,
    name: String,
    format: String,
    labels: Option<u32>,
}

#[derive(Serialize)]
struct DatasetInfo {
    name: String,
    format: Option<String>,
    series: usize,
    series_count: usize,
    extent: [u32; 3],
    frames: u32,
    interval: f32,
    spacing: [f32; 3],
    levels: usize,
    stored_levels: usize,
    channels: Vec<ChannelSummary>,
}

pub(crate) fn info(input: &str, series: Option<usize>, json: bool) -> Result<String, Error> {
    let source = if input.starts_with("s3://")
        || input.starts_with("http://")
        || input.starts_with("https://")
    {
        grana_image::Source::remote_series(input.to_string(), series.unwrap_or(0))
    } else {
        grana_image::Source::file_series(PathBuf::from(input), series.unwrap_or(0))
    };
    let image =
        grana_image::Image::open(&source).map_err(|error| Error::command(error.to_string()))?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    let spacing = pyramid.level(0).spacing();
    let channels = pyramid
        .channels()
        .iter()
        .enumerate()
        .map(|(index, channel)| ChannelSummary {
            index,
            name: channel.name().to_string(),
            format: format!("{:?}", channel.format()),
            labels: channel.labels(),
        })
        .collect::<Vec<_>>();
    let info = DatasetInfo {
        name: image.resolved_name().to_string(),
        format: image.format().map(|format| format!("{format:?}")),
        series: image.selected(),
        series_count: image.series().len(),
        extent: [extent.x(), extent.y(), extent.z()],
        frames: pyramid.frame_count(),
        interval: pyramid.frame_interval(),
        spacing: [spacing.x(), spacing.y(), spacing.z()],
        levels: pyramid.level_count(),
        stored_levels: pyramid.stored(),
        channels,
    };
    if json {
        return Ok(format!("{}\n", serde_json::to_string(&info)?));
    }
    let mut output = String::new();
    output.push_str(&format!("name {}\n", info.name));
    output.push_str(&format!(
        "format {}\n",
        info.format.as_deref().unwrap_or("unknown")
    ));
    output.push_str(&format!(
        "series {} of {}\n",
        info.series + 1,
        info.series_count
    ));
    output.push_str(&format!(
        "extent {}x{}x{}\n",
        info.extent[0], info.extent[1], info.extent[2]
    ));
    output.push_str(&format!("frames {}\n", info.frames));
    output.push_str(&format!("interval {}\n", number(info.interval)));
    output.push_str(&format!(
        "spacing {}x{}x{}\n",
        number(info.spacing[0]),
        number(info.spacing[1]),
        number(info.spacing[2])
    ));
    output.push_str(&format!(
        "levels {} ({} stored)\n",
        info.levels, info.stored_levels
    ));
    output.push_str(&format!("channels {}\n", info.channels.len()));
    for channel in &info.channels {
        let labels = channel
            .labels
            .map(|labels| format!(" labels={labels}"))
            .unwrap_or_default();
        output.push_str(&format!(
            "channel {} {} {}{labels}\n",
            channel.index, channel.name, channel.format
        ));
    }
    Ok(output)
}

pub(crate) fn clear_cache() -> Result<String, Error> {
    let bytes = grana_image::clear_cache()
        .and_then(|pyramid| grana_pipeline::surface::clear_cache().map(|surface| pyramid + surface))
        .map_err(|error| Error::command(format!("failed to clear the derived cache: {error}")))?;
    grana_log::info!(target: "grana::cache", bytes, "cleared the derived cache");
    Ok(format!(
        "cleared {:.1} MiB\n",
        bytes as f64 / (1024.0 * 1024.0)
    ))
}

pub(crate) fn config_command(command: ConfigCommand) -> Result<String, Error> {
    match command {
        ConfigCommand::Path => {
            let data =
                grana_dir::data().ok_or_else(|| Error::command("no data directory is assigned"))?;
            let cache = grana_dir::cache()
                .ok_or_else(|| Error::command("no cache directory is assigned"))?;
            Ok(format!(
                "data {}\ncache {}\n",
                data.display(),
                cache.display()
            ))
        }
        ConfigCommand::Show { json } => {
            let data =
                grana_dir::data().ok_or_else(|| Error::command("no data directory is assigned"))?;
            let cache = grana_dir::cache()
                .ok_or_else(|| Error::command("no cache directory is assigned"))?;
            let s3 = grana_net::s3::Config::load();
            let configured = s3.ready();
            if json {
                let value = serde_json::json!({
                    "data": data.display().to_string(),
                    "cache": cache.display().to_string(),
                    "s3": {
                        "configured": configured,
                        "endpoint": (!s3.endpoint.trim().is_empty()).then(|| s3.endpoint.clone()),
                        "region": (!s3.region.trim().is_empty()).then(|| s3.region.clone()),
                    }
                });
                return Ok(format!("{}\n", serde_json::to_string(&value)?));
            }
            let mut output = format!(
                "data {}\ncache {}\ns3 {}\n",
                data.display(),
                cache.display(),
                if configured {
                    "configured"
                } else {
                    "unconfigured"
                }
            );
            if configured {
                output.push_str(&format!("endpoint {}\n", s3.endpoint));
                output.push_str(&format!("region {}\n", s3.region));
            }
            Ok(output)
        }
        ConfigCommand::S3 { command } => match command {
            S3Command::Set {
                endpoint,
                region,
                access_key,
                secret_key,
                session_token,
            } => {
                let config = grana_net::s3::Config {
                    endpoint,
                    region,
                    access_key,
                    secret_key,
                    session_token: session_token.filter(|token| !token.trim().is_empty()),
                };
                if !config.ready() {
                    return Err(Error::command(
                        "s3 credentials need a non-empty endpoint, region, access key and secret key",
                    ));
                }
                config.save().map_err(Error::command)?;
                Ok("saved s3 credentials\n".to_string())
            }
            S3Command::Clear => {
                grana_net::s3::Config::default()
                    .save()
                    .map_err(Error::command)?;
                Ok("cleared s3 credentials\n".to_string())
            }
        },
    }
}

fn capabilities(entry: &grana_plugin_host::Entry) -> Vec<&'static str> {
    let capabilities = entry.capabilities();
    let mut parts = Vec::new();
    if capabilities.channel {
        parts.push("channel");
    }
    if capabilities.transform {
        parts.push("transform");
    }
    if capabilities.measure {
        parts.push("measure");
    }
    parts
}

pub(crate) fn plugin_command(command: PluginCommand) -> Result<String, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List { json } => {
            let entries = registry.entries();
            if json {
                let items = entries
                    .iter()
                    .map(|entry| {
                        #[derive(Serialize)]
                        struct Item<'a> {
                            name: &'a str,
                            version: u32,
                            capabilities: Vec<&'static str>,
                        }
                        Item {
                            name: entry.name(),
                            version: entry.version(),
                            capabilities: capabilities(entry),
                        }
                    })
                    .collect::<Vec<_>>();
                return Ok(format!("{}\n", serde_json::to_string(&items)?));
            }
            let mut output = String::new();
            for entry in &entries {
                output.push_str(&format!(
                    "{} {} {}\n",
                    entry.name(),
                    entry.version(),
                    capabilities(entry).join(",")
                ));
            }
            Ok(output)
        }
        PluginCommand::Install { source } => {
            let entry = registry
                .install(&source)
                .map_err(|error| Error::command(error.to_string()))?;
            Ok(format!("installed {} {}\n", entry.name(), entry.version()))
        }
        PluginCommand::Remove { name } => {
            registry
                .remove(&name)
                .map_err(|error| Error::command(error.to_string()))?;
            Ok(format!("removed {name}\n"))
        }
    }
}
