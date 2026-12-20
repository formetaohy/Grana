use crate::{Code, Error};

struct Report {
    lines: Vec<String>,
    ok: usize,
    warn: usize,
    fail: usize,
}

impl Report {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            ok: 0,
            warn: 0,
            fail: 0,
        }
    }

    fn row(&mut self, status: &str, area: &str, detail: impl std::fmt::Display) {
        let detail = detail.to_string().replace(['\r', '\n'], " ");
        self.lines
            .push(format!("{status} {area} {}", detail.trim()));
    }

    fn ok(&mut self, area: &str, detail: impl std::fmt::Display) {
        self.ok += 1;
        let detail = detail.to_string().replace(['\r', '\n'], " ");
        self.lines.push(format!("{area} {}", detail.trim()));
    }

    fn warn(&mut self, area: &str, detail: impl std::fmt::Display) {
        self.warn += 1;
        self.row("warn", area, detail);
    }

    fn fail(&mut self, area: &str, detail: impl std::fmt::Display) {
        self.fail += 1;
        self.row("fail", area, detail);
    }

    fn fix(&mut self, area: &str, command: impl std::fmt::Display) {
        let command = command.to_string().replace(['\r', '\n'], " ");
        self.lines.push(format!("fix {area} {}", command.trim()));
    }
}

fn quoted(path: &std::path::Path) -> String {
    format!("\"{}\"", path.display())
}

fn mkdir_command(path: &std::path::Path) -> String {
    if cfg!(windows) {
        format!("New-Item -ItemType Directory -Force -Path {}", quoted(path))
    } else {
        format!("mkdir -p {}", quoted(path))
    }
}

fn remove_command(path: &std::path::Path) -> String {
    if cfg!(windows) {
        format!("Remove-Item -LiteralPath {}", quoted(path))
    } else {
        format!("rm -f {}", quoted(path))
    }
}

fn writable_command(path: &std::path::Path) -> String {
    if cfg!(windows) {
        format!("attrib -R {}", quoted(path))
    } else {
        format!("chmod -R u+w {}", quoted(path))
    }
}

fn check_directory(
    report: &mut Report,
    area: &str,
    path: Option<std::path::PathBuf>,
    missing_ok: bool,
) {
    let Some(path) = path else {
        report.fail(area, "no directory assigned");
        if area == "data" {
            report.fix(
                area,
                "set APPDATA (Windows) or XDG_DATA_HOME (Unix) to a writable directory",
            );
        } else {
            report.fix(
                area,
                "set LOCALAPPDATA (Windows) or XDG_CACHE_HOME (Unix) to a writable directory",
            );
        }
        return;
    };
    match std::fs::metadata(&path) {
        Ok(metadata) if !metadata.is_dir() => {
            report.fail(area, format!("{} is not a directory", path.display()));
            report.fix(area, remove_command(&path));
        }
        Ok(metadata) if metadata.permissions().readonly() => {
            report.fail(area, format!("{} is read-only", path.display()));
            report.fix(area, writable_command(&path));
        }
        Ok(_) => report.ok(area, path.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if missing_ok {
                report.ok(area, format!("{} missing", path.display()));
            } else {
                report.warn(area, format!("{} missing", path.display()));
                report.fix(area, mkdir_command(&path));
            }
        }
        Err(error) => {
            report.fail(area, format!("{}: {error}", path.display()));
            report.fix(area, writable_command(&path));
        }
    }
}

fn check_gpu(report: &mut Report) {
    let adapters = grana_gpu::adapters();
    let opened = grana_gpu::Headless::shared();
    match &opened {
        Ok(headless) => report.ok(
            "gpu",
            format!("{} adapters={}", headless.description(), adapters.len()),
        ),
        Err(error) => {
            report.fail("gpu", error);
            for adapter in &adapters {
                report.row(
                    "adapter",
                    adapter.name(),
                    format!(
                        "backend={} kind={} vendor={:04x} device={:04x} ok={}",
                        adapter.backend(),
                        adapter.kind(),
                        adapter.vendor(),
                        adapter.device(),
                        adapter.supported()
                    ),
                );
            }
            let supported = adapters
                .iter()
                .filter(|adapter| adapter.supported())
                .map(|adapter| adapter.name())
                .collect::<Vec<_>>();
            match grana_gpu::adapter_filter() {
                Some(filter) => {
                    report.fix(
                        "gpu",
                        format!(
                            "unset GRANA_GPU_ADAPTER={filter} or set it to one of: {}",
                            supported.join(", ")
                        ),
                    );
                }
                None => report.fix(
                    "gpu",
                    "install a Vulkan or Metal driver with texture binding arrays, or set GRANA_GPU_ADAPTER",
                ),
            }
        }
    }
    if let Some(lost) = grana_gpu::health() {
        report.fail("gpu", format!("device lost: {}", lost.detail));
        report.fix("gpu", "restart the command or update the graphics driver");
    }
}

fn check_plugins(report: &mut Report) {
    let registry = grana_plugin_host::Registry::installed();
    let entries = registry.entries();
    let diagnostics = registry.diagnostics();
    let channels = registry.channel_list();
    let locks = registry.lock_list();
    let trust = registry.trust_policy();
    if diagnostics.is_empty()
        && let (Ok(channels), Ok(locks), Ok(policy)) = (&channels, &locks, &trust)
    {
        let invalid = entries
            .iter()
            .filter(|entry| entry.signature().status() == "invalid")
            .count();
        let unsigned = entries
            .iter()
            .filter(|entry| entry.signature().status() == "unsigned")
            .count();
        let healthy = !(policy.require_signature() && policy.keys() == 0)
            && invalid == 0
            && !(policy.require_signature() && unsigned > 0);
        if healthy {
            report.ok += 4;
            report.lines.push(format!(
                "plugins installed={} wasmtime channels={} locks={} keys={} require_signature={}",
                entries.len(),
                channels.len(),
                locks.len(),
                policy.keys(),
                policy.require_signature()
            ));
            return;
        }
    }
    if diagnostics.is_empty() {
        report.ok(
            "plugin-runtime",
            format!("installed={} wasmtime", entries.len()),
        );
    } else {
        report.warn(
            "plugin-runtime",
            format!("installed={} broken={}", entries.len(), diagnostics.len()),
        );
        for diagnostic in &diagnostics {
            report.row("plugin", diagnostic.path(), diagnostic.reason());
            report.fix(
                "plugin",
                format!("grana plugin validate \"{}\"", diagnostic.path()),
            );
        }
    }
    let root = registry.root();
    match channels {
        Ok(channels) => report.ok("plugin-channel", format!("channels={}", channels.len())),
        Err(error) => {
            report.fail("plugin-channel", &error);
            match &root {
                Some(root) => report.fix(
                    "plugin-channel",
                    remove_command(&root.join("channels.toml")),
                ),
                None => report.fix("plugin-channel", error.hint()),
            }
        }
    }
    match locks {
        Ok(locks) => report.ok("plugin-lock", format!("locks={}", locks.len())),
        Err(error) => {
            report.fail("plugin-lock", &error);
            match &root {
                Some(root) => report.fix("plugin-lock", remove_command(&root.join("locks.toml"))),
                None => report.fix("plugin-lock", error.hint()),
            }
        }
    }
    match trust {
        Ok(policy) => {
            let invalid = entries
                .iter()
                .filter(|entry| entry.signature().status() == "invalid")
                .count();
            let unsigned = entries
                .iter()
                .filter(|entry| entry.signature().status() == "unsigned")
                .count();
            if policy.require_signature() && policy.keys() == 0 {
                report.fail("trust", "require_signature=true keys=0");
                report.fix(
                    "trust",
                    "grana plugin trust add <name> <public-key> --channels stable",
                );
            } else if invalid > 0 {
                report.fail(
                    "trust",
                    format!(
                        "keys={} require_signature={} invalid={invalid}",
                        policy.keys(),
                        policy.require_signature()
                    ),
                );
                report.fix("trust", "grana plugin list");
            } else if policy.require_signature() && unsigned > 0 {
                report.warn(
                    "trust",
                    format!(
                        "keys={} require_signature=true unsigned={unsigned}",
                        policy.keys()
                    ),
                );
                report.fix("trust", "grana plugin list");
            } else {
                report.ok(
                    "trust",
                    format!(
                        "keys={} require_signature={}",
                        policy.keys(),
                        policy.require_signature()
                    ),
                );
            }
        }
        Err(error) => {
            report.fail("trust", &error);
            match &root {
                Some(root) => report.fix("trust", remove_command(&root.join("trust.toml"))),
                None => report.fix("trust", error.hint()),
            }
        }
    }
}

fn check_remote(report: &mut Report) {
    let config = grana_net::s3::Config::load();
    let fields = [
        &config.endpoint,
        &config.region,
        &config.access_key,
        &config.secret_key,
    ];
    if config.ready() {
        report.ok(
            "remote",
            format!(
                "s3=on endpoint={} region={}",
                config.endpoint.trim(),
                config.region.trim()
            ),
        );
    } else if fields.iter().all(|field| field.trim().is_empty()) {
        report.ok("remote", "s3=off");
    } else {
        report.warn("remote", "s3=incomplete");
        report.fix(
            "remote",
            "grana config s3 set --endpoint <url> --region <region> --access-key <key> --secret-key <secret>",
        );
    }
}

pub(crate) fn run() -> Result<String, Error> {
    let mut report = Report::new();
    check_directory(&mut report, "data", grana_dir::data(), false);
    check_directory(&mut report, "cache", grana_dir::cache(), true);
    check_gpu(&mut report);
    check_plugins(&mut report);
    check_remote(&mut report);
    let checks = report.ok + report.warn + report.fail;
    let header = match report.fail > 0 {
        true => format!(
            "failed checks={checks} warn={} fail={}",
            report.warn, report.fail
        ),
        false => format!("ok checks={checks} warn={}", report.warn),
    };
    let mut output = format!("{header}\n");
    for line in report.lines {
        output.push_str(&line);
        output.push('\n');
    }
    if report.fail > 0 {
        return Err(
            Error::failed_with(format!("{} failed checks", report.fail), output).coded(Code::Check),
        );
    }
    Ok(output)
}
