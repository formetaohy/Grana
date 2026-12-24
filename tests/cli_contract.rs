use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

const HELP_SECTION_BUDGET: usize = 730;
const HELP_TOTAL_BUDGET: usize = 11750;

struct Workspace {
    root: PathBuf,
    repo: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = std::env::temp_dir().join(format!(
            "grana-contract-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for directory in [
            "appdata/grana",
            "localappdata/grana",
            "data",
            "cache",
            "home",
        ] {
            std::fs::create_dir_all(root.join(directory)).unwrap();
        }
        Self { root, repo }
    }

    fn command(&self, arguments: &[String]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_grana"));
        command
            .args(arguments)
            .current_dir(&self.root)
            .env("APPDATA", self.root.join("appdata"))
            .env("LOCALAPPDATA", self.root.join("localappdata"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("HOME", self.root.join("home"))
            .env("NO_COLOR", "1")
            .env("CLICOLOR", "0")
            .env("TERM", "dumb")
            .env_remove("GRANA_GPU_ADAPTER")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, arguments: &[String]) -> Output {
        self.command(arguments).output().unwrap()
    }

    fn normalize(&self, text: &str) -> String {
        let mut normalized = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace(&self.root.display().to_string(), "<tmp>")
            .replace(&self.repo.display().to_string(), "<repo>")
            .replace('\\', "/")
            .replace("grana.exe", "grana")
            .replace("<tmp>/appdata/grana", "<data>")
            .replace("<tmp>/data/grana", "<data>")
            .replace("<tmp>/localappdata/grana", "<cache>")
            .replace("<tmp>/cache/grana", "<cache>");
        normalized = scrub_hashes(&normalized);
        normalized = scrub_bytes(&normalized);
        let mut lines = Vec::new();
        for line in normalized.lines() {
            let parts = line.split_whitespace().collect::<Vec<_>>();
            if parts.first() == Some(&"ok") && parts.get(1) == Some(&"gpu") {
                let indent = line
                    .chars()
                    .take_while(|character| *character == ' ')
                    .collect::<String>();
                lines.push(format!("{indent}ok gpu <adapter>"));
            } else if line.starts_with("  metrics ") {
                lines.push("  metrics <volatile>".to_string());
            } else if line.contains('=') && !line.starts_with("  ") {
                lines.push(scrub_values(line));
            } else {
                lines.push(line.to_string());
            }
        }
        let mut result = lines.join("\n");
        if normalized.ends_with('\n') {
            result.push('\n');
        }
        result
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn scrub_hashes(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_hexdigit() {
            let start = index;
            while index < bytes.len() && bytes[index].is_ascii_hexdigit() {
                index += 1;
            }
            let run = &text[start..index];
            if run.len() >= 32 {
                out.push_str("<hash>");
            } else {
                out.push_str(run);
            }
        } else {
            let character = text[index..].chars().next().unwrap();
            out.push(character);
            index += character.len_utf8();
        }
    }
    out
}

fn volatile_key(key: &str) -> bool {
    matches!(
        key,
        "ms" | "mem_peak"
            | "gpu_peak"
            | "peak_memory_bytes"
            | "budget_bytes"
            | "bytes"
            | "evict_bytes"
            | "mem_budget"
            | "gpu_budget"
            | "live"
            | "cache_hits"
            | "retries"
    ) || key.ends_with("_bytes")
        || key.ends_with("_ms")
}

fn scrub_bytes(text: &str) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut output = String::new();
    for line in text.split('\n') {
        if !output.is_empty() {
            output.push('\n');
        }
        let mut words = line.split(' ').peekable();
        let mut rebuilt = String::new();
        while let Some(word) = words.next() {
            let number = !word.is_empty()
                && word
                    .chars()
                    .all(|character| character.is_ascii_digit() || character == '.');
            if number
                && let Some(next) = words.peek()
                && UNITS.contains(&next.trim_end_matches(','))
            {
                rebuilt.push_str("<bytes>");
                if next.ends_with(',') {
                    rebuilt.push(',');
                }
                rebuilt.push(' ');
                words.next();
                continue;
            }
            rebuilt.push_str(word);
            rebuilt.push(' ');
        }
        if rebuilt.ends_with(' ') && !line.ends_with(' ') {
            rebuilt.pop();
        }
        output.push_str(&rebuilt);
    }
    output
}

fn scrub_values(line: &str) -> String {
    line.split(' ')
        .map(|word| match word.split_once('=') {
            Some((key, _)) if volatile_key(key) => format!("{key}=?"),
            _ => word.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokens(text: &str) -> usize {
    let mut count = 0usize;
    let mut run = 0usize;
    for character in text.chars() {
        if character.is_ascii_alphanumeric() || character == '_' {
            run += 1;
        } else {
            if run > 0 {
                count += run.div_ceil(4);
                run = 0;
            }
            if !character.is_whitespace() {
                count += 1;
            }
        }
    }
    count + run.div_ceil(4)
}

struct Recorder {
    name: &'static str,
    text: String,
    sections: Vec<(String, usize)>,
}

impl Recorder {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            text: String::new(),
            sections: Vec::new(),
        }
    }

    fn add(&mut self, label: &str, content: &str) {
        let mut content = content.replace("\r\n", "\n").replace('\r', "\n");
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        let _ = write!(self.text, "=== {label} ===\n{content}");
        self.sections.push((label.to_string(), tokens(&content)));
    }

    fn finish(self, section_budget: usize, total_budget: usize, update: bool) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/snapshots")
            .join(format!("{}.txt", self.name));
        if update {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &self.text).unwrap();
        }
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| {
                panic!(
                    "missing snapshot {}: {error}; run with UPDATE_SNAPSHOTS=1",
                    path.display()
                )
            })
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        assert_eq!(expected, self.text, "snapshot {} changed", self.name);
        let total = tokens(&self.text);
        let (worst_label, worst) = self
            .sections
            .iter()
            .max_by_key(|(_, value)| *value)
            .map(|(label, value)| (label.as_str(), *value))
            .unwrap_or(("", 0));
        assert!(
            worst <= section_budget,
            "{} largest section {worst_label} uses {worst} tokens, budget {section_budget}",
            self.name
        );
        assert!(
            total <= total_budget,
            "{} uses {total} tokens, budget {total_budget}",
            self.name
        );
    }
}

fn child_commands(output: &str) -> Vec<String> {
    let mut children = Vec::new();
    let mut in_commands = false;
    for line in output.lines() {
        if line.trim() == "Commands:" {
            in_commands = true;
            continue;
        }
        if !in_commands {
            continue;
        }
        if line.trim().is_empty() {
            break;
        }
        if !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let name = line
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(',');
        if !name.is_empty() && name != "help" && !name.contains(',') {
            children.push(name.to_string());
        }
    }
    children
}

#[test]
fn help_outputs_match_snapshot_and_token_budget() {
    let workspace = Workspace::new();
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let mut recorder = Recorder::new("help");
    let mut seen = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(Vec::<String>::new());
    while let Some(path) = queue.pop_front() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let mut arguments = path.clone();
        arguments.push("--help".to_string());
        let output = workspace.run(&arguments);
        assert!(output.status.success(), "{arguments:?}");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let label = if path.is_empty() {
            "grana --help".to_string()
        } else {
            format!("grana {} --help", path.join(" "))
        };
        recorder.add(&label, &workspace.normalize(&text));
        for child in child_commands(&text) {
            let mut next = path.clone();
            next.push(child);
            queue.push_back(next);
        }
    }
    assert!(
        seen.len() > 30,
        "help traversal found only {} pages",
        seen.len()
    );
    recorder.finish(HELP_SECTION_BUDGET, HELP_TOTAL_BUDGET, update);
}
