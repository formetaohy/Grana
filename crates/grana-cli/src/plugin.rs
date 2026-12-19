use crate::Error;
use crate::command::{PluginCommand, PluginInitArgs, PluginSchemaArgs, PluginTrustCommand};

fn plugin_error(error: grana_plugin_host::PluginError) -> Error {
    Error::hinted(error.to_string(), error.hint())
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

fn digest(text: Option<String>) -> Result<Option<grana_plugin_api::Digest>, Error> {
    match text {
        Some(text) => grana_plugin_api::Digest::parse(&text)
            .map(Some)
            .ok_or_else(|| Error::invalid_hint("--digest expects 64 hexadecimal digits", "pass the sha256 digest printed by `grana plugin validate` or `grana plugin list`")),
        None => Ok(None),
    }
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

fn trust(
    registry: &grana_plugin_host::Registry,
    command: PluginTrustCommand,
) -> Result<String, Error> {
    match command {
        PluginTrustCommand::Add {
            name,
            public_key,
            channels,
        } => {
            let key = registry
                .trust_add(&name, &public_key, &channels)
                .map_err(plugin_error)?;
            Ok(format!(
                "trusted {} {} {}\n",
                key.name(),
                key.public_key(),
                key.channels().join(",")
            ))
        }
        PluginTrustCommand::Remove { name } => {
            registry.trust_remove(&name).map_err(plugin_error)?;
            Ok(format!("untrusted {name}\n"))
        }
        PluginTrustCommand::List => {
            let keys = registry.trust_list().map_err(plugin_error)?;
            if keys.is_empty() {
                return Ok("no trusted keys\n".to_string());
            }
            let mut output = String::new();
            for key in keys {
                output.push_str(&format!(
                    "key {} {} {}\n",
                    key.name(),
                    key.public_key(),
                    key.channels().join(",")
                ));
            }
            Ok(output)
        }
    }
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
            let entry = grana_plugin_host::Registry::check(&source).map_err(plugin_error)?;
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
                let entries = registry.dev(Some(&source)).map_err(plugin_error)?;
                let entry = entries.first().expect("a linked plugin yields an entry");
                Ok(format!(
                    "linked {} {} {}\n",
                    entry.name(),
                    entry.version(),
                    entry.digest()
                ))
            }
            None => {
                let entries = registry.dev(None).map_err(plugin_error)?;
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
        PluginCommand::Install {
            source,
            digest: text,
            channel,
        } => {
            let expected = digest(text)?;
            let entry = registry
                .install_source_with(&source, expected, channel.as_deref())
                .map_err(plugin_error)?;
            Ok(format!(
                "installed {} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Rollback { name, version } => {
            let entry = registry.rollback(&name, version).map_err(plugin_error)?;
            Ok(format!(
                "rolled back {} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Remove { name } => {
            registry.remove(&name).map_err(plugin_error)?;
            Ok(format!("removed {name}\n"))
        }
        PluginCommand::Trust { command } => trust(registry, command),
        PluginCommand::Keygen { output } => {
            let public = grana_plugin_host::generate_key(&output).map_err(plugin_error)?;
            Ok(format!("created {}\npublic {}\n", output.display(), public))
        }
        PluginCommand::Sign {
            source,
            key,
            channel,
        } => {
            let path =
                grana_plugin_host::sign_package(&source, &key, &channel).map_err(plugin_error)?;
            Ok(format!("signed {}\n", path.display()))
        }
        PluginCommand::Export { name, output } => {
            let path = registry.export(&name, &output).map_err(plugin_error)?;
            Ok(format!("exported {}\n", path.display()))
        }
        PluginCommand::Import {
            archive,
            digest: text,
            channel,
        } => {
            let expected = digest(text)?;
            let entry = registry
                .import(&archive, expected, channel.as_deref())
                .map_err(plugin_error)?;
            Ok(format!(
                "imported {} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Audit { limit } => {
            if limit == 0 {
                return Err(Error::invalid_hint(
                    "--limit must be a positive whole number",
                    "omit --limit or pass a positive number such as --limit 20",
                ));
            }
            let entries = registry.audit(limit).map_err(plugin_error)?;
            if entries.is_empty() {
                return Ok("no plugin audit records\n".to_string());
            }
            let mut output = String::new();
            for entry in entries {
                output.push_str(&format!(
                    "{} {} {} {} {} {} {}\n",
                    entry.at(),
                    entry.action(),
                    entry.name(),
                    entry.version(),
                    entry.digest(),
                    entry.signature(),
                    entry.source()
                ));
            }
            Ok(output)
        }
    }
}
