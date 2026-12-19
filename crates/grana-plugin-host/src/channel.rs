use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::registry::PluginError;
use crate::trust::valid_channel;

const CHANNEL_FILE: &str = "channels.toml";

const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    name: String,
    source: String,
}

impl Channel {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn source(&self) -> &str {
        &self.source
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelFile {
    format: u32,
    #[serde(default, rename = "channel")]
    channels: Vec<Channel>,
}

fn read(root: &Path) -> Result<ChannelFile, PluginError> {
    let path = root.join(CHANNEL_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ChannelFile {
                format: FORMAT,
                channels: Vec::new(),
            });
        }
        Err(error) => return Err(PluginError::io("read", &path, error)),
    };
    let file = toml::from_str::<ChannelFile>(&text).map_err(|error| PluginError::Channels {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if file.format != FORMAT {
        return Err(PluginError::Channels {
            path: path.display().to_string(),
            detail: format!("format {} is not supported", file.format),
        });
    }
    for channel in &file.channels {
        if !valid_channel(&channel.name) {
            return Err(PluginError::Channels {
                path: path.display().to_string(),
                detail: format!("the channel name {} is not a plain name", channel.name),
            });
        }
        if channel.source.trim().is_empty() || channel.source != channel.source.trim() {
            return Err(PluginError::Channels {
                path: path.display().to_string(),
                detail: format!("the channel {} has an empty or padded source", channel.name),
            });
        }
    }
    Ok(file)
}

fn write(root: &Path, file: &ChannelFile) -> Result<(), PluginError> {
    fs::create_dir_all(root).map_err(|error| PluginError::io("create", root, error))?;
    let path = root.join(CHANNEL_FILE);
    let text = toml::to_string_pretty(file).map_err(|error| PluginError::Channels {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))
}

pub(crate) fn list(root: &Path) -> Result<Vec<Channel>, PluginError> {
    Ok(read(root)?.channels)
}

pub(crate) fn get(root: &Path, name: &str) -> Result<Option<Channel>, PluginError> {
    Ok(read(root)?
        .channels
        .into_iter()
        .find(|channel| channel.name == name))
}

pub(crate) fn set(root: &Path, name: &str, source: &str) -> Result<Channel, PluginError> {
    if !valid_channel(name) {
        return Err(PluginError::ChannelName {
            name: name.to_string(),
        });
    }
    if source.trim().is_empty() || source != source.trim() {
        return Err(PluginError::ChannelSource {
            name: name.to_string(),
        });
    }
    let mut file = read(root)?;
    let channel = Channel {
        name: name.to_string(),
        source: source.to_string(),
    };
    match file.channels.iter_mut().find(|held| held.name == name) {
        Some(held) => *held = channel.clone(),
        None => file.channels.push(channel.clone()),
    }
    write(root, &file)?;
    Ok(channel)
}

pub(crate) fn remove(root: &Path, name: &str) -> Result<(), PluginError> {
    let mut file = read(root)?;
    let before = file.channels.len();
    file.channels.retain(|channel| channel.name != name);
    if file.channels.len() == before {
        return Err(PluginError::NoChannel {
            name: name.to_string(),
        });
    }
    write(root, &file)
}
