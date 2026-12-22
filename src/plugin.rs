use crate::command::{
    PluginChannelCommand, PluginCommand, PluginInitArgs, PluginLockCommand, PluginSchemaArgs,
    PluginTrustCommand,
};
use crate::format::Table;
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
        false => parts.join(", "),
    }
}

fn parameter_counts(entry: &grana_plugin_host::Entry) -> String {
    [
        ("channel", grana_plugin_api::Capability::Channel),
        ("transform", grana_plugin_api::Capability::Transform),
        ("measure", grana_plugin_api::Capability::Measure),
    ]
    .into_iter()
    .map(|(label, capability)| format!("{label} {}", entry.parameters(capability).len()))
    .collect::<Vec<_>>()
    .join(", ")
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

fn signature_text(entry: &grana_plugin_host::Entry) -> String {
    let status = entry.signature();
    match status.status() {
        "verified" => format!(
            "verified by {} on channel {}",
            status.key().unwrap_or("-"),
            status.channel().unwrap_or("-")
        ),
        other => other.to_string(),
    }
}

fn signature_notes(entry: &grana_plugin_host::Entry) -> String {
    let status = entry.signature();
    let mut output = String::new();
    if let Some(detail) = status.detail() {
        output.push_str(&format!("  reason {}: {detail}\n", entry.name()));
    }
    if let Some(hint) = status.hint() {
        output.push_str(&format!("  hint {}: {hint}\n", entry.name()));
    }
    output
}

fn version_change(previous: u32, current: u32, changed: bool) -> String {
    match changed {
        true => format!("{previous} -> {current}"),
        false => format!("{current} (up to date)"),
    }
}

fn locked(value: Option<u32>) -> String {
    value.map_or_else(|| "-".to_string(), |version| version.to_string())
}

fn schema(arguments: PluginSchemaArgs) -> Result<String, Error> {
    let text = grana_plugin_api::Manifest::schema_text(arguments.kind.as_deref())
        .map_err(|error| Error::failed(error.to_string()).coded(Code::Plugin))?;
    match arguments.output {
        Some(path) => {
            grana_file::write(&path, format!("{text}\n").as_bytes()).map_err(|error| {
                Error::hinted(
                    format!("failed to write {}: {error}", path.display()),
                    "choose a writable json output path",
                )
                .coded(Code::Output)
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
            .ok_or_else(|| {
                Error::invalid_hint(
                    "--name names the plugin when the folder has no name",
                    "pass --name my-plugin",
                )
            })?,
    };
    let files = grana_plugin_api::scaffold(&arguments.directory, &name).map_err(|error| {
        Error::hinted(
            error.to_string(),
            "choose a writable empty folder for the plugin project",
        )
        .coded(Code::Output)
    })?;
    Ok(format!(
        "{}\n  {}\n",
        arguments.directory.display(),
        crate::format::noun(files.len(), "file")
    ))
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
                key.channels().join(","),
                key.public_key()
            ))
        }
        PluginTrustCommand::Remove { name } => {
            registry.trust_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginTrustCommand::List => {
            let keys = registry.trust_list().map_err(plugin_error)?;
            let mut table = Table::new(&["name", "channels", "public_key"]);
            for key in keys {
                table.push([
                    key.name().to_string(),
                    key.channels().join(","),
                    key.public_key().to_string(),
                ]);
            }
            Ok(table.render())
        }
    }
}

fn channel(
    registry: &grana_plugin_host::Registry,
    command: PluginChannelCommand,
) -> Result<String, Error> {
    match command {
        PluginChannelCommand::Add { name, source } => {
            let channel = registry.channel_set(&name, &source).map_err(plugin_error)?;
            Ok(format!("{} {}\n", channel.name(), channel.source()))
        }
        PluginChannelCommand::Remove { name } => {
            registry.channel_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
        PluginChannelCommand::List => {
            let channels = registry.channel_list().map_err(plugin_error)?;
            let mut table = Table::new(&["name", "source"]);
            for channel in channels {
                table.push([channel.name().to_string(), channel.source().to_string()]);
            }
            Ok(table.render())
        }
    }
}

fn lock(
    registry: &grana_plugin_host::Registry,
    command: PluginLockCommand,
) -> Result<String, Error> {
    match command {
        PluginLockCommand::List => {
            let locks = registry.lock_list().map_err(plugin_error)?;
            let mut table = Table::new(&["name", "version"]);
            for lock in locks {
                table.push([lock.name().to_string(), lock.version().to_string()]);
            }
            Ok(table.render())
        }
        PluginLockCommand::Add { name, version } => {
            let lock = registry.lock_set(&name, version).map_err(plugin_error)?;
            Ok(format!("{} {}\n", lock.name(), lock.version()))
        }
        PluginLockCommand::Remove { name } => {
            registry.lock_remove(&name).map_err(plugin_error)?;
            Ok(format!("{name}\n"))
        }
    }
}

fn timestamp(seconds: u64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(seconds as i64) else {
        return seconds.to_string();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z",
        datetime.year(),
        datetime.month() as u8,
        datetime.day(),
        datetime.hour(),
        datetime.minute(),
        datetime.second()
    )
}

pub(crate) fn run(command: PluginCommand) -> Result<String, Error> {
    let registry = grana_plugin_host::Registry::installed();
    match command {
        PluginCommand::List => {
            let entries = registry.entries();
            let mut output = String::new();
            if !entries.is_empty() {
                let mut table = Table::new(&[
                    "name",
                    "version",
                    "capabilities",
                    "signature",
                    "channel",
                    "key",
                    "digest",
                ]);
                for entry in &entries {
                    let status = entry.signature();
                    table.push([
                        entry.name().to_string(),
                        entry.version().to_string(),
                        capabilities(entry),
                        status.status().to_string(),
                        status.channel().unwrap_or("-").to_string(),
                        status.key().unwrap_or("-").to_string(),
                        entry.digest().to_string(),
                    ]);
                }
                output.push_str(&table.render());
                for entry in &entries {
                    output.push_str(&signature_notes(entry));
                }
            }
            Ok(output)
        }
        PluginCommand::Init(arguments) => init(arguments),
        PluginCommand::Schema(arguments) => schema(arguments),
        PluginCommand::Validate { source } => {
            let entry = grana_plugin_host::Registry::check(&source).map_err(plugin_error)?;
            let mut output = format!(
                "ok plugin {}\n  version {}\n  digest {}\n  capabilities {}\n  parameters {}\n  signature {}\n",
                entry.name(),
                entry.version(),
                entry.digest(),
                capabilities(&entry),
                parameter_counts(&entry),
                signature_text(&entry)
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
                let mut table =
                    Table::new(&["name", "version", "digest", "signature", "locked", "source"]);
                for preview in &previews {
                    table.push([
                        preview.name().to_string(),
                        version_change(preview.previous(), preview.current(), preview.changed()),
                        preview.digest().to_string(),
                        preview.signature().to_string(),
                        locked(preview.locked()),
                        preview.source().to_string(),
                    ]);
                }
                return Ok(table.render());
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
            let mut table = Table::new(&["name", "version", "digest", "signature", "locked"]);
            for outcome in batch.outcomes() {
                table.push([
                    outcome.name().to_string(),
                    version_change(outcome.previous(), outcome.current(), outcome.changed()),
                    outcome.digest().to_string(),
                    outcome.signature().to_string(),
                    locked(outcome.locked()),
                ]);
            }
            Ok(table.render())
        }
        PluginCommand::Channel { command } => channel(registry, command),
        PluginCommand::Lock { command } => lock(registry, command),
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
                let mut table = Table::new(&["name", "version", "digest"]);
                for entry in &entries {
                    table.push([
                        entry.name().to_string(),
                        entry.version().to_string(),
                        entry.digest().to_string(),
                    ]);
                }
                Ok(table.render())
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
            Ok(format!("{}\n  public {}\n", output.display(), public))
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
            let mut table = Table::new(&[
                "at",
                "action",
                "name",
                "version",
                "signature",
                "source",
                "digest",
            ]);
            for entry in entries {
                table.push([
                    timestamp(entry.at()),
                    entry.action().to_string(),
                    entry.name().to_string(),
                    entry.version().to_string(),
                    entry.signature().to_string(),
                    entry.source().to_string(),
                    entry.digest().to_string(),
                ]);
            }
            Ok(table.render())
        }
    }
}
