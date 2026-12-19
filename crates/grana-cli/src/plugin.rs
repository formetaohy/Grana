use crate::Error;
use crate::command::{PluginCommand, PluginInitArgs, PluginSchemaArgs};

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

fn parameter_counts(entry: &grana_plugin_host::Entry) -> String {
    [
        ("channel", grana_plugin_api::Capability::Channel),
        ("transform", grana_plugin_api::Capability::Transform),
        ("measure", grana_plugin_api::Capability::Measure),
    ]
    .into_iter()
    .map(|(label, capability)| format!("{label}={}", entry.parameters(capability).len()))
    .collect::<Vec<_>>()
    .join(" ")
}

fn schema(arguments: PluginSchemaArgs) -> Result<String, Error> {
    let text = grana_plugin_api::Manifest::schema_text(arguments.kind.as_deref())
        .map_err(|error| Error::failed(error.to_string()))?;
    match arguments.output {
        Some(path) => {
            grana_file::write(&path, format!("{text}\n").as_bytes()).map_err(|error| {
                Error::failed(format!("failed to write {}: {error}", path.display()))
            })?;
            Ok(format!("{}\n", path.display()))
        }
        None => Ok(format!("{text}\n")),
    }
}

fn init(arguments: PluginInitArgs) -> Result<String, Error> {
    let name = match arguments.name {
        Some(name) => name,
        None => arguments
            .directory
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .ok_or_else(|| Error::invalid("--name names the plugin when the folder has no name"))?,
    };
    let files = grana_plugin_api::scaffold(&arguments.directory, &name)
        .map_err(|error| Error::failed(error.to_string()))?;
    let mut output = String::new();
    for file in files {
        output.push_str(&format!("created {}\n", file.display()));
    }
    output.push_str(&format!(
        "next grana plugin dev {}\n",
        arguments.directory.display()
    ));
    Ok(output)
}

pub(crate) fn run(command: PluginCommand) -> Result<String, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List => {
            let entries = registry.entries();
            let mut output = String::new();
            if entries.is_empty() {
                output.push_str("no plugins installed\n");
            }
            for entry in &entries {
                output.push_str(&format!(
                    "{} {} {} {}\n",
                    entry.name(),
                    entry.version(),
                    entry.digest(),
                    capabilities(entry).join(",")
                ));
            }
            for diagnostic in registry.diagnostics() {
                output.push_str(&format!(
                    "failed {} {}\nhint {} {}\n",
                    diagnostic.path(),
                    diagnostic.reason(),
                    diagnostic.path(),
                    diagnostic.hint()
                ));
            }
            Ok(output)
        }
        PluginCommand::Init(arguments) => init(arguments),
        PluginCommand::Schema(arguments) => schema(arguments),
        PluginCommand::Validate { source } => {
            let entry = grana_plugin_host::Registry::check(&source)
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!(
                "ok {} {} {}\ncapabilities {}\nparameters {}\n",
                entry.name(),
                entry.version(),
                entry.digest(),
                capabilities(&entry).join(","),
                parameter_counts(&entry)
            ))
        }
        PluginCommand::Dev { source } => match source {
            Some(source) => {
                let entries = registry
                    .dev(Some(&source))
                    .map_err(|error| Error::failed(error.to_string()))?;
                let entry = entries.first().expect("a linked plugin yields an entry");
                Ok(format!(
                    "linked {} {} {}\n",
                    entry.name(),
                    entry.version(),
                    entry.digest()
                ))
            }
            None => {
                let entries = registry
                    .dev(None)
                    .map_err(|error| Error::failed(error.to_string()))?;
                if entries.is_empty() {
                    return Ok("no development plugins linked\n".to_string());
                }
                let mut output = String::new();
                for entry in &entries {
                    output.push_str(&format!(
                        "linked {} {} {}\n",
                        entry.name(),
                        entry.version(),
                        entry.digest()
                    ));
                }
                Ok(output)
            }
        },
        PluginCommand::Install { source, digest } => {
            let expected = match digest {
                Some(text) => Some(
                    grana_plugin_api::Digest::parse(&text)
                        .ok_or_else(|| Error::invalid("--digest expects 64 hexadecimal digits"))?,
                ),
                None => None,
            };
            let entry = registry
                .install_source(&source, expected)
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!(
                "installed {} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Rollback { name, version } => {
            let entry = registry
                .rollback(&name, version)
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!(
                "rolled back {} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Remove { name } => {
            registry
                .remove(&name)
                .map_err(|error| Error::failed(error.to_string()))?;
            Ok(format!("removed {name}\n"))
        }
    }
}
