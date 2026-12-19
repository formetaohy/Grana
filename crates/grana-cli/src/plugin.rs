use crate::Error;
use crate::command::{
    PluginChannelCommand, PluginCommand, PluginInitArgs, PluginLockCommand, PluginSchemaArgs,
    PluginTrustCommand,
};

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

fn preview_line(preview: &grana_plugin_host::UpdatePreview) -> String {
    let lock = preview
        .locked()
        .map(|version| format!(" locked={version}"))
        .unwrap_or_default();
    if preview.changed() {
        format!(
            "preview {} {} -> {} digest {} -> {} {}{} source {}\n",
            preview.name(),
            preview.previous(),
            preview.current(),
            preview.previous_digest(),
            preview.digest(),
            preview.signature(),
            lock,
            preview.source()
        )
    } else {
        format!(
            "preview {} up-to-date {} digest {} {}{} source {}\n",
            preview.name(),
            preview.current(),
            preview.digest(),
            preview.signature(),
            lock,
            preview.source()
        )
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

fn signature(entry: &grana_plugin_host::Entry) -> String {
    let status = entry.signature();
    let mut output = format!(
        "signature {} {} channel={} key={}\n",
        entry.name(),
        status.status(),
        status.channel().unwrap_or("none"),
        status.key().unwrap_or("none")
    );
    if let Some(detail) = status.detail() {
        output.push_str(&format!("reason {} {}\n", entry.name(), detail));
    }
    if let Some(hint) = status.hint() {
        output.push_str(&format!("hint {} {}\n", entry.name(), hint));
    }
    output
}

fn channel(
    registry: &grana_plugin_host::Registry,
    command: PluginChannelCommand,
) -> Result<String, Error> {
    match command {
        PluginChannelCommand::Set { name, source } => {
            let channel = registry.channel_set(&name, &source).map_err(plugin_error)?;
            Ok(format!("channel {} {}\n", channel.name(), channel.source()))
        }
        PluginChannelCommand::Remove { name } => {
            registry.channel_remove(&name).map_err(plugin_error)?;
            Ok(format!("removed channel {name}\n"))
        }
        PluginChannelCommand::List => {
            let channels = registry.channel_list().map_err(plugin_error)?;
            if channels.is_empty() {
                return Ok("no plugin channels\n".to_string());
            }
            let mut output = String::new();
            for channel in channels {
                output.push_str(&format!(
                    "channel {} {}\n",
                    channel.name(),
                    channel.source()
                ));
            }
            Ok(output)
        }
    }
}

fn lock(
    registry: &grana_plugin_host::Registry,
    command: PluginLockCommand,
) -> Result<String, Error> {
    match command {
        PluginLockCommand::Set { name, version } => {
            let lock = registry.lock_set(&name, version).map_err(plugin_error)?;
            Ok(format!("locked {} {}\n", lock.name(), lock.version()))
        }
        PluginLockCommand::Remove { name } => {
            registry.lock_remove(&name).map_err(plugin_error)?;
            Ok(format!("unlocked {name}\n"))
        }
        PluginLockCommand::List => {
            let locks = registry.lock_list().map_err(plugin_error)?;
            if locks.is_empty() {
                return Ok("no locked plugins\n".to_string());
            }
            let mut output = String::new();
            for lock in locks {
                output.push_str(&format!("lock {} {}\n", lock.name(), lock.version()));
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
                output.push_str(&signature(entry));
            }
            for lock in registry.lock_list().map_err(plugin_error)? {
                output.push_str(&format!("lock {} {}\n", lock.name(), lock.version()));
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
            let status = entry.signature();
            let mut output = format!(
                "ok {} {} {}\ncapabilities {}\nparameters {}\nsignature {} {}\nchannel {}\nkey {}\n",
                entry.name(),
                entry.version(),
                entry.digest(),
                capabilities(&entry).join(","),
                parameter_counts(&entry),
                entry.name(),
                status.status(),
                status.channel().unwrap_or("none"),
                status.key().unwrap_or("none")
            );
            if let Some(detail) = status.detail() {
                output.push_str(&format!("reason {} {}\n", entry.name(), detail));
            }
            if let Some(hint) = status.hint() {
                output.push_str(&format!("hint {} {}\n", entry.name(), hint));
            }
            Ok(output)
        }
        PluginCommand::Update {
            name,
            all,
            channel: release,
            version,
            source,
            archive,
            dry_run,
        } => {
            if archive.is_some() && source.is_some() {
                return Err(Error::invalid_hint(
                    "--archive and --source cannot be combined",
                    "pass one package source, either --archive <file> or --source <source>",
                ));
            }
            if all && name.is_some() {
                return Err(Error::invalid_hint(
                    "--all updates every installed plugin and takes no plugin name",
                    "omit the plugin name or omit --all to update one plugin",
                ));
            }
            if dry_run {
                let previews = registry
                    .preview_update(
                        name.as_deref(),
                        release.as_deref(),
                        version,
                        source.as_deref(),
                        archive.as_deref(),
                    )
                    .map_err(plugin_error)?;
                if previews.is_empty() {
                    return Ok("no plugins installed\n".to_string());
                }
                let mut output = String::new();
                for preview in &previews {
                    output.push_str(&preview_line(preview));
                }
                return Ok(output);
            }
            let batch = registry
                .update_batch(
                    name.as_deref(),
                    release.as_deref(),
                    version,
                    source.as_deref(),
                    archive.as_deref(),
                )
                .map_err(plugin_error)?;
            if batch.outcomes().is_empty() {
                return Ok("no plugins installed\n".to_string());
            }
            let mut output = String::new();
            for preview in batch.previews() {
                output.push_str(&preview_line(preview));
            }
            for outcome in batch.outcomes() {
                let lock = outcome
                    .locked()
                    .map(|version| format!(" locked={version}"))
                    .unwrap_or_default();
                if outcome.changed() {
                    output.push_str(&format!(
                        "updated {} {} -> {} {} {}{}\n",
                        outcome.name(),
                        outcome.previous(),
                        outcome.current(),
                        outcome.digest(),
                        outcome.signature(),
                        lock
                    ));
                } else {
                    output.push_str(&format!(
                        "up to date {} {}{}\n",
                        outcome.name(),
                        outcome.current(),
                        lock
                    ));
                }
            }
            Ok(output)
        }
        PluginCommand::Channel { command } => channel(registry, command),
        PluginCommand::Lock(arguments) => match arguments.command {
            Some(command) => lock(registry, command),
            None => {
                let Some(name) = arguments.name else {
                    return Err(Error::invalid_hint(
                        "lock needs a plugin name or one of set, remove or list",
                        "run `grana plugin lock my-plugin --version 2` or `grana plugin lock list`",
                    ));
                };
                let lock = registry
                    .lock_set(&name, arguments.version)
                    .map_err(plugin_error)?;
                Ok(format!("locked {} {}\n", lock.name(), lock.version()))
            }
        },
        PluginCommand::Unlock { name } => {
            registry.lock_remove(&name).map_err(plugin_error)?;
            Ok(format!("unlocked {name}\n"))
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
        PluginCommand::SignIndex {
            source,
            key,
            channel,
        } => {
            let path =
                grana_plugin_host::sign_index(&source, &key, &channel).map_err(plugin_error)?;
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
