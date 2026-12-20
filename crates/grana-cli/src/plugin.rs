use crate::command::{
    PluginChannelCommand, PluginCommand, PluginInitArgs, PluginLockArgs, PluginSchemaArgs,
    PluginTrustCommand,
};
use crate::{Code, Error};

fn plugin_error(error: grana_plugin_host::PluginError) -> Error {
    Error::hinted(error.to_string(), error.hint()).coded(Code::Plugin)
}

fn capabilities(entry: &grana_plugin_host::Entry) -> String {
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
    match parts.is_empty() {
        true => "-".to_string(),
        false => parts.join(","),
    }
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
            .ok_or_else(|| {
                Error::invalid_hint(
                    "--digest expects 64 hexadecimal digits",
                    "pass the sha256 printed by grana plugin validate or list",
                )
            }),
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
            "preview {} {}->{} {} sig={}{} src={}\n",
            preview.name(),
            preview.previous(),
            preview.current(),
            preview.digest(),
            preview.signature(),
            lock,
            preview.source()
        )
    } else {
        format!(
            "preview {} up-to-date {} {} sig={}{} src={}\n",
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
    Ok(format!(
        "init {} files={}\nnext grana plugin dev {}\n",
        arguments.directory.display(),
        files.len(),
        arguments.directory.display()
    ))
}

fn signature_fields(entry: &grana_plugin_host::Entry) -> String {
    let status = entry.signature();
    format!(
        "sig={} ch={} key={}",
        status.status(),
        status.channel().unwrap_or("-"),
        status.key().unwrap_or("-")
    )
}

fn signature_notes(entry: &grana_plugin_host::Entry) -> String {
    let status = entry.signature();
    let mut output = String::new();
    if let Some(detail) = status.detail() {
        output.push_str(&format!("reason {} {detail}\n", entry.name()));
    }
    if let Some(hint) = status.hint() {
        output.push_str(&format!("hint {} {hint}\n", entry.name()));
    }
    output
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
                "{} {} {}\n",
                key.name(),
                key.public_key(),
                key.channels().join(",")
            ))
        }
        PluginTrustCommand::Remove { name } => {
            registry.trust_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginTrustCommand::List => {
            let keys = registry.trust_list().map_err(plugin_error)?;
            let mut output = String::new();
            for key in keys {
                output.push_str(&format!(
                    "{} {} {}\n",
                    key.name(),
                    key.public_key(),
                    key.channels().join(",")
                ));
            }
            Ok(output)
        }
    }
}

fn channel(
    registry: &grana_plugin_host::Registry,
    command: PluginChannelCommand,
) -> Result<String, Error> {
    match command {
        PluginChannelCommand::Set { name, source } => {
            let channel = registry.channel_set(&name, &source).map_err(plugin_error)?;
            Ok(format!("{} {}\n", channel.name(), channel.source()))
        }
        PluginChannelCommand::Remove { name } => {
            registry.channel_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginChannelCommand::List => {
            let channels = registry.channel_list().map_err(plugin_error)?;
            let mut output = String::new();
            for channel in channels {
                output.push_str(&format!("{} {}\n", channel.name(), channel.source()));
            }
            Ok(output)
        }
    }
}

fn locks(
    registry: &grana_plugin_host::Registry,
    arguments: PluginLockArgs,
) -> Result<String, Error> {
    let Some(name) = arguments.name else {
        let locks = registry.lock_list().map_err(plugin_error)?;
        let mut output = String::new();
        for lock in locks {
            output.push_str(&format!("{} {}\n", lock.name(), lock.version()));
        }
        return Ok(output);
    };
    let lock = registry
        .lock_set(&name, arguments.version)
        .map_err(plugin_error)?;
    Ok(format!("{} {}\n", lock.name(), lock.version()))
}

pub(crate) fn run(command: PluginCommand) -> Result<String, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List => {
            let entries = registry.entries();
            let locks = registry.lock_list().map_err(plugin_error)?;
            let diagnostics = registry.diagnostics();
            let mut output = String::new();
            for entry in &entries {
                output.push_str(&format!(
                    "{} {} {} caps={} {}\n",
                    entry.name(),
                    entry.version(),
                    entry.digest(),
                    capabilities(entry),
                    signature_fields(entry)
                ));
                output.push_str(&signature_notes(entry));
            }
            for lock in locks {
                output.push_str(&format!("lock {} {}\n", lock.name(), lock.version()));
            }
            for diagnostic in diagnostics {
                output.push_str(&format!(
                    "broken {} {}\nfix {} {}\n",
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
            let mut output = format!(
                "{} {} {}\ncaps {} params {}\n{}\n",
                entry.name(),
                entry.version(),
                entry.digest(),
                capabilities(&entry),
                parameter_counts(&entry),
                signature_fields(&entry)
            );
            output.push_str(&signature_notes(&entry));
            Ok(output)
        }
        PluginCommand::Update {
            name,
            channel: release,
            version,
            source,
            archive,
            dry_run,
        } => {
            if archive.is_some() && source.is_some() {
                return Err(Error::invalid_hint(
                    "--archive and --source cannot be combined",
                    "pass --archive <file> or --source <source>",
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
                    return Ok(String::new());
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
                return Ok(String::new());
            }
            let mut output = String::new();
            for outcome in batch.outcomes() {
                let lock = outcome
                    .locked()
                    .map(|version| format!(" locked={version}"))
                    .unwrap_or_default();
                if outcome.changed() {
                    output.push_str(&format!(
                        "update {} {}->{} {} sig={}{}\n",
                        outcome.name(),
                        outcome.previous(),
                        outcome.current(),
                        outcome.digest(),
                        outcome.signature(),
                        lock
                    ));
                } else {
                    output.push_str(&format!(
                        "up-to-date {} {}{}\n",
                        outcome.name(),
                        outcome.current(),
                        lock
                    ));
                }
            }
            Ok(output)
        }
        PluginCommand::Channel { command } => channel(registry, command),
        PluginCommand::Lock(arguments) => locks(registry, arguments),
        PluginCommand::Unlock { name } => {
            registry.lock_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginCommand::Dev { source } => match source {
            Some(source) => {
                let entries = registry.dev(Some(&source)).map_err(plugin_error)?;
                let entry = entries.first().expect("a linked plugin yields an entry");
                Ok(format!(
                    "{} {} {}\n",
                    entry.name(),
                    entry.version(),
                    entry.digest()
                ))
            }
            None => {
                let entries = registry.dev(None).map_err(plugin_error)?;
                let mut output = String::new();
                for entry in &entries {
                    output.push_str(&format!(
                        "{} {} {}\n",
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
                "{} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Rollback { name, version } => {
            let entry = registry.rollback(&name, version).map_err(plugin_error)?;
            Ok(format!(
                "{} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Remove { name } => {
            registry.remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginCommand::Trust { command } => trust(registry, command),
        PluginCommand::Keygen { output } => {
            let public = grana_plugin_host::generate_key(&output).map_err(plugin_error)?;
            Ok(format!("{}\npublic {}\n", output.display(), public))
        }
        PluginCommand::Sign {
            source,
            key,
            channel,
        } => {
            let path =
                grana_plugin_host::sign_package(&source, &key, &channel).map_err(plugin_error)?;
            Ok(format!("{}\n", path.display()))
        }
        PluginCommand::SignIndex {
            source,
            key,
            channel,
        } => {
            let path =
                grana_plugin_host::sign_index(&source, &key, &channel).map_err(plugin_error)?;
            Ok(format!("{}\n", path.display()))
        }
        PluginCommand::Export { name, output } => {
            let path = registry.export(&name, &output).map_err(plugin_error)?;
            Ok(format!("{}\n", path.display()))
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
                "{} {} {}\n",
                entry.name(),
                entry.version(),
                entry.digest()
            ))
        }
        PluginCommand::Audit { limit } => {
            if limit == 0 {
                return Err(Error::invalid_hint(
                    "--limit must be positive",
                    "omit --limit or pass --limit 20",
                ));
            }
            let entries = registry.audit(limit).map_err(plugin_error)?;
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
