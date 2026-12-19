use crate::Error;
use crate::command::PluginCommand;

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

pub(crate) fn run(command: PluginCommand) -> Result<String, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List => {
            let entries = registry.entries();
            if entries.is_empty() {
                return Ok("no plugins installed\n".to_string());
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
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!("installed {} {}\n", entry.name(), entry.version()))
        }
        PluginCommand::Remove { name } => {
            registry
                .remove(&name)
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!("removed {name}\n"))
        }
    }
}
