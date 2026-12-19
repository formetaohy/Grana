use serde::Serialize;

use crate::Error;
use crate::command::PluginCommand;
use crate::output::Reply;

#[derive(Serialize)]
struct PluginView {
    name: String,
    version: u32,
    capabilities: Vec<&'static str>,
}

impl PluginView {
    fn of(entry: &grana_plugin_host::Entry) -> Self {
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
        Self {
            name: entry.name().to_string(),
            version: entry.version(),
            capabilities: parts,
        }
    }
}

#[derive(Serialize)]
struct PluginList {
    plugins: Vec<PluginView>,
}

#[derive(Serialize)]
struct PluginRemoved {
    name: String,
}

pub(crate) fn run(command: PluginCommand) -> Result<Reply, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List => {
            let plugins = registry
                .entries()
                .iter()
                .map(PluginView::of)
                .collect::<Vec<_>>();
            let text = if plugins.is_empty() {
                "no plugins installed\n".to_string()
            } else {
                plugins
                    .iter()
                    .map(|plugin| {
                        format!(
                            "{} {} {}\n",
                            plugin.name,
                            plugin.version,
                            plugin.capabilities.join(",")
                        )
                    })
                    .collect::<String>()
            };
            Reply::new(text, PluginList { plugins })
        }
        PluginCommand::Install { source } => {
            let entry = registry
                .install(&source)
                .map_err(|error| Error::failed(error.to_string()))?;
            let plugin = PluginView::of(&entry);
            let text = format!("installed {} {}\n", plugin.name, plugin.version);
            Reply::new(text, plugin)
        }
        PluginCommand::Remove { name } => {
            registry
                .remove(&name)
                .map_err(|error| Error::failed(error.to_string()))?;
            let text = format!("removed {name}\n");
            Reply::new(text, PluginRemoved { name })
        }
    }
}
