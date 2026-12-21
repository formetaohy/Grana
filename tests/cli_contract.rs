use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

const HELP_SECTION_BUDGET: usize = 690;
const HELP_TOTAL_BUDGET: usize = 11020;
const COMPACT_SECTION_BUDGET: usize = 190;
const COMPACT_TOTAL_BUDGET: usize = 1495;
const ERROR_SECTION_BUDGET: usize = 88;
const ERROR_TOTAL_BUDGET: usize = 1520;
const EVENT_SECTION_BUDGET: usize = 122;
const EVENT_TOTAL_BUDGET: usize = 645;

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

    fn asset(&self, relative: &str) -> String {
        self.repo.join(relative).display().to_string()
    }

    fn write(&self, relative: &str, content: &[u8]) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    fn write_text(&self, relative: &str, content: &str) {
        self.write(relative, content.as_bytes());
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

    fn run_str(&self, arguments: &[&str]) -> Output {
        self.run(
            &arguments
                .iter()
                .map(|argument| (*argument).to_string())
                .collect::<Vec<_>>(),
        )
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
                lines.push("ok gpu <adapter>".to_string());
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

    fn prepare(&self) {
        self.write_text(
            "spec.toml",
            "name = \"tiny\"\nextent = [8, 8, 2]\nspacing = [1.0, 1.0, 1.0]\nformat = \"u8\"\nsignal = { kind = \"plane\", axis = \"x\", frequency = 1.0, baseline = 0.1, amplitude = 0.8 }\n",
        );
        self.write_text("recipe.toml", "[[steps]]\naction = \"time\"\nframe = 0\n");
        self.write_tiles();
        self.write_bdv();
    }

    fn write_tiles(&self) {
        let source = self.repo.join("assets/data/nikon_brightfield.nd2");
        for name in ["a.nd2", "b.nd2"] {
            let destination = self.root.join("tiles").join(name);
            std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
            std::fs::copy(&source, destination).unwrap();
        }
    }

    fn write_bdv(&self) {
        let hdf5 = self.root.join("data.h5");
        let values = (0..8u32 * 8 * 4)
            .map(|index| (100 + index % 51) as u16)
            .collect::<Vec<_>>();
        let mut builder = hdf5_pure::FileBuilder::new();
        let mut time = builder.create_group("t00000");
        for setup in 0..2u32 {
            let mut group = time.create_group(&format!("s{setup:02}"));
            let mut level = group.create_group("0");
            let mut data = values.clone();
            for value in &mut data {
                *value = value.wrapping_add(setup as u16);
            }
            level
                .create_dataset("cells")
                .with_u16_data(&data)
                .with_shape(&[4, 8, 8]);
            group.add_group(level.finish());
            time.add_group(group.finish());
        }
        builder.add_group(time.finish());
        builder.write(&hdf5).unwrap();
        let setups = (0..2u32)
            .map(|setup| {
                format!(
                    "<ViewSetup><id>{setup}</id><name>view {setup}</name><size>8 8 4</size><voxelSize><size>1.0 1.0 1.0</size><unit>micrometer</unit></voxelSize><attributes><channel>{setup}</channel></attributes></ViewSetup>"
                )
            })
            .collect::<String>();
        let registrations = (0..2u32)
            .map(|setup| {
                format!(
                    "<ViewRegistration timepoint=\"0\" setup=\"{setup}\"><ViewTransform type=\"affine\"><affine>1 0 0 0 0 1 0 0 0 0 1 0</affine></ViewTransform></ViewRegistration>"
                )
            })
            .collect::<String>();
        let text = format!(
            "<SpimData><BasePath>.</BasePath><SequenceDescription><ImageLoader format=\"bdv.hdf5\"><hdf5>data.h5</hdf5></ImageLoader><ViewSetups><Attributes name=\"channel\"><Channel><id>0</id><name>DAPI</name></Channel><Channel><id>1</id><name>GFP</name></Channel></Attributes>{setups}</ViewSetups><Timepoints type=\"range\"><first>0</first><last>0</last></Timepoints></SequenceDescription><ViewRegistrations>{registrations}</ViewRegistrations></SpimData>"
        );
        self.write_text("data.xml", &text);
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
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "missing snapshot {}: {error}; run with UPDATE_SNAPSHOTS=1",
                path.display()
            )
        });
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

fn success(workspace: &Workspace, arguments: &[&str]) -> String {
    let output = workspace.run_str(arguments);
    assert!(
        output.status.success(),
        "grana {} failed: {}",
        arguments.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    workspace.normalize(&String::from_utf8_lossy(&output.stdout))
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

#[test]
fn compact_records_match_snapshot_and_token_budget() {
    let workspace = Workspace::new();
    workspace.prepare();
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let czi = workspace.asset("assets/data/zeiss_tzyx.czi");
    let ims = workspace.asset("assets/data/imaris_convallaria.ims");
    let tcyx = workspace.asset("assets/data/tcyx.ome.zarr");
    workspace.write_text(
        "report.toml",
        "kind = \"demo\"\ntarget = \"sample\"\nmachine = \"test\"\nrepeats = 1\n\n[[run]]\nlabel = \"run-1\"\n\n[[run.metric]]\nname = \"wall_ms\"\nvalue = 12.5\nunit = \"ms\"\nbetter = \"lower\"\n",
    );
    workspace.write_text(
        "thresholds.toml",
        "[[check]]\nkind = \"demo\"\nlabel = \"run-1\"\nmetric = \"wall_ms\"\nmax = 20.0\n",
    );
    workspace.write_text(
        "baseline.toml",
        "kind = \"demo\"\ntarget = \"sample\"\nmachine = \"test\"\nrepeats = 1\n\n[[run]]\nlabel = \"run-1\"\n\n[[run.metric]]\nname = \"wall_ms\"\nvalue = 10.0\nunit = \"ms\"\nbetter = \"lower\"\n",
    );
    workspace.write_text(
        "candidate.toml",
        "kind = \"demo\"\ntarget = \"sample\"\nmachine = \"test\"\nrepeats = 1\n\n[[run]]\nlabel = \"run-1\"\n\n[[run.metric]]\nname = \"wall_ms\"\nvalue = 11.0\nunit = \"ms\"\nbetter = \"lower\"\n",
    );
    let mut recorder = Recorder::new("compact");

    recorder.add(
        "synthesize dry-run",
        &success(
            &workspace,
            &["synthesize", "spec.toml", "out.ome.zarr", "--dry-run"],
        ),
    );
    recorder.add(
        "synthesize run",
        &success(&workspace, &["synthesize", "spec.toml", "out.ome.zarr"]),
    );
    recorder.add(
        "inspect zarr",
        &success(&workspace, &["inspect", "out.ome.zarr"]),
    );
    recorder.add(
        "validate zarr",
        &success(&workspace, &["validate", "out.ome.zarr"]),
    );
    recorder.add(
        "verify synthesize",
        &success(&workspace, &["verify", "out.ome.zarr"]),
    );
    recorder.add("inspect raw", &success(&workspace, &["inspect", &czi]));
    recorder.add(
        "validate raw czi",
        &success(&workspace, &["validate", &czi]),
    );
    recorder.add(
        "validate raw ims",
        &success(&workspace, &["validate", &ims]),
    );
    recorder.add(
        "protocol init",
        &success(
            &workspace,
            &[
                "protocol",
                "init",
                "out.ome.zarr",
                "--preset",
                "spots",
                "--output",
                "protocol.toml",
            ],
        ),
    );
    recorder.add(
        "validate protocol",
        &success(&workspace, &["validate", "protocol.toml"]),
    );
    recorder.add(
        "validate protocol base",
        &success(
            &workspace,
            &["validate", "protocol.toml", "--base", "protocol.toml"],
        ),
    );
    recorder.add(
        "protocol sweep",
        &success(
            &workspace,
            &[
                "protocol",
                "sweep",
                "protocol.toml",
                "--step",
                "set:spots",
                "--parameter",
                "contrast",
                "--values",
                "0.1,0.2",
                "--output",
                "variants",
            ],
        ),
    );
    recorder.add(
        "protocol diff",
        &success(
            &workspace,
            &[
                "protocol",
                "diff",
                "protocol.toml",
                "variants/set-spots-contrast-0.toml",
            ],
        ),
    );
    recorder.add(
        "protocol schema type",
        &success(
            &workspace,
            &[
                "protocol",
                "schema",
                "--type",
                "Protocol",
                "--output",
                "protocol.schema.json",
            ],
        ),
    );
    recorder.add(
        "analyze dry-run",
        &success(
            &workspace,
            &[
                "analyze",
                "protocol.toml",
                "out.ome.zarr",
                "results",
                "--jobs",
                "1",
                "--dry-run",
            ],
        ),
    );
    recorder.add(
        "render dry-run",
        &success(
            &workspace,
            &[
                "render",
                &tcyx,
                "out.png",
                "--width",
                "64",
                "--height",
                "64",
                "--frame",
                "0",
                "--jobs",
                "1",
                "--gpu-budget",
                "1024",
                "--memory-budget",
                "1024",
                "--dry-run",
            ],
        ),
    );
    recorder.add(
        "stitch dry-run",
        &success(
            &workspace,
            &["stitch", "tiles", "stitched.ome.zarr", "1x2", "--dry-run"],
        ),
    );
    recorder.add(
        "deconvolve dry-run",
        &success(
            &workspace,
            &[
                "deconvolve",
                "data.xml",
                "restored.ome.zarr",
                "--channel",
                "all",
                "--na",
                "0=1.4",
                "--na",
                "1=1.4",
                "--wavelength",
                "0=0.52",
                "--wavelength",
                "1=0.64",
                "--iterations",
                "2",
                "--dry-run",
            ],
        ),
    );
    recorder.add(
        "project dry-run",
        &success(
            &workspace,
            &[
                "project",
                "build",
                "out.ome.zarr",
                "recipe.toml",
                "project.grana",
                "--dry-run",
            ],
        ),
    );
    recorder.add("config show", &success(&workspace, &["config", "show"]));
    recorder.add(
        "config s3 set",
        &success(
            &workspace,
            &[
                "config",
                "s3",
                "set",
                "--endpoint",
                "https://s3.example.com",
                "--region",
                "us-east-1",
                "--access-key",
                "examplekey",
                "--secret-key",
                "examplesecret",
            ],
        ),
    );
    recorder.add("config show s3", &success(&workspace, &["config", "show"]));
    recorder.add(
        "config s3 clear",
        &success(&workspace, &["config", "s3", "clear"]),
    );
    recorder.add("cache clear", &success(&workspace, &["cache", "clear"]));
    recorder.add("plugin list", &success(&workspace, &["plugin", "list"]));
    recorder.add(
        "plugin schema type",
        &success(
            &workspace,
            &[
                "plugin",
                "schema",
                "--type",
                "Manifest",
                "--output",
                "manifest.schema.json",
            ],
        ),
    );
    recorder.add("plugin audit", &success(&workspace, &["plugin", "audit"]));
    recorder.add(
        "bench baseline list",
        &success(&workspace, &["bench", "baseline", "list"]),
    );
    recorder.add(
        "bench check",
        &success(
            &workspace,
            &[
                "bench",
                "check",
                "report.toml",
                "--thresholds",
                "thresholds.toml",
            ],
        ),
    );
    recorder.add(
        "bench compare",
        &success(
            &workspace,
            &["bench", "compare", "baseline.toml", "candidate.toml"],
        ),
    );
    recorder.add("doctor", &success(&workspace, &["doctor"]));
    recorder.finish(COMPACT_SECTION_BUDGET, COMPACT_TOTAL_BUDGET, update);
}

#[test]
fn error_codes_and_hints_match_snapshot() {
    let workspace = Workspace::new();
    workspace.prepare();
    let tcyx = workspace.asset("assets/data/tcyx.ome.zarr");
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let mut recorder = Recorder::new("errors");
    success(&workspace, &["synthesize", "spec.toml", "out.ome.zarr"]);
    success(
        &workspace,
        &[
            "protocol",
            "init",
            "out.ome.zarr",
            "--preset",
            "spots",
            "--output",
            "protocol.toml",
        ],
    );
    workspace.write_text(
        "report.toml",
        "kind = \"demo\"\ntarget = \"sample\"\nmachine = \"test\"\nrepeats = 1\n\n[[run]]\nlabel = \"run-1\"\n\n[[run.metric]]\nname = \"wall_ms\"\nvalue = 12.5\nunit = \"ms\"\nbetter = \"lower\"\n",
    );
    workspace.write_text(
        "thresholds.toml",
        "[[check]]\nkind = \"demo\"\nlabel = \"run-1\"\nmetric = \"wall_ms\"\nmax = 10.0\n",
    );
    let mut record = |label: &str, arguments: &[&str]| {
        record_failure(&workspace, &mut recorder, label, arguments);
    };
    record("usage missing argument", &["inspect"]);
    record(
        "usage gpu budget",
        &[
            "render",
            &tcyx,
            "out.png",
            "--width",
            "64",
            "--height",
            "64",
            "--gpu-budget",
            "0",
        ],
    );
    record(
        "usage analyze jobs",
        &[
            "analyze",
            "protocol.toml",
            "out.ome.zarr",
            "results",
            "--jobs",
            "0",
        ],
    );
    record(
        "usage validate base",
        &["validate", "out.ome.zarr", "--base", "protocol.toml"],
    );
    record(
        "usage headers only",
        &["validate", "protocol.toml", "--headers-only"],
    );
    record("input missing", &["validate", "missing.czi"]);
    record(
        "input channel",
        &[
            "deconvolve",
            "data.xml",
            "restored.ome.zarr",
            "--channel",
            "7",
            "--na",
            "1.4",
            "--wavelength",
            "0.52",
        ],
    );
    record(
        "usage optics ambiguous",
        &[
            "deconvolve",
            "data.xml",
            "restored.ome.zarr",
            "--channel",
            "all",
            "--na",
            "1.4",
            "--wavelength",
            "0.52",
        ],
    );
    record(
        "usage optics missing channel",
        &[
            "deconvolve",
            "data.xml",
            "restored.ome.zarr",
            "--channel",
            "all",
            "--na",
            "0=1.4",
            "--wavelength",
            "0=0.52",
            "--wavelength",
            "1=0.64",
        ],
    );
    record(
        "output target is file",
        &[
            "analyze",
            "protocol.toml",
            "out.ome.zarr",
            "spec.toml",
            "--jobs",
            "1",
            "--dry-run",
        ],
    );
    record(
        "conflict resume",
        &[
            "project",
            "build",
            "out.ome.zarr",
            "recipe.toml",
            "missing.grana",
            "--resume",
        ],
    );
    record(
        "check bench threshold",
        &[
            "bench",
            "check",
            "report.toml",
            "--thresholds",
            "thresholds.toml",
        ],
    );
    workspace.write("out.ome.zarr/0/zarr.json", b"{\"corrupted\":true}");
    record("check verify", &["verify", "out.ome.zarr"]);
    record(
        "budget stitch memory",
        &[
            "stitch",
            "tiles",
            "budget.ome.zarr",
            "1x2",
            "--memory-budget",
            "1",
        ],
    );
    record(
        "render missing input",
        &["render", "missing.czi", "out.png"],
    );
    record(
        "render output format",
        &[
            "render", &tcyx, "out.xyz", "--width", "64", "--height", "64",
        ],
    );
    record(
        "render output size",
        &[
            "render",
            &tcyx,
            "small.png",
            "--width",
            "10",
            "--height",
            "10",
        ],
    );
    record(
        "deconvolve missing xml",
        &[
            "deconvolve",
            "missing.xml",
            "restored.ome.zarr",
            "--na",
            "1.4",
            "--wavelength",
            "0.52",
        ],
    );
    record(
        "deconvolve output target",
        &[
            "deconvolve",
            "data.xml",
            "spec.toml",
            "--na",
            "1.4",
            "--wavelength",
            "0.52",
        ],
    );
    record(
        "stitch missing tiles",
        &["stitch", "missing_tiles", "out.ome.zarr", "1x2"],
    );
    record(
        "stitch grid mismatch",
        &["stitch", "tiles", "out.ome.zarr", "2x2"],
    );
    record(
        "project missing input",
        &[
            "project",
            "build",
            "missing.zarr",
            "recipe.toml",
            "out.grana",
        ],
    );
    record(
        "analyze missing protocol",
        &["analyze", "missing.toml", "out.ome.zarr", "results-missing"],
    );
    record(
        "analyze missing datasets",
        &[
            "analyze",
            "protocol.toml",
            "missing_datasets",
            "results-missing",
        ],
    );
    record(
        "analyze plate filter misses",
        &[
            "analyze",
            "protocol.toml",
            "out.ome.zarr",
            "results-filter",
            "--well",
            "A01",
            "--dry-run",
        ],
    );
    recorder.finish(ERROR_SECTION_BUDGET, ERROR_TOTAL_BUDGET, update);
}

fn record_failure(workspace: &Workspace, recorder: &mut Recorder, label: &str, arguments: &[&str]) {
    let output = workspace.run_str(arguments);
    assert!(
        !output.status.success(),
        "grana {} unexpectedly succeeded",
        arguments.join(" ")
    );
    let stdout = workspace.normalize(&String::from_utf8_lossy(&output.stdout));
    let stderr = workspace.normalize(&String::from_utf8_lossy(&output.stderr));
    let mut content = format!("exit={}\n", output.status.code().unwrap_or(-1));
    for line in stdout.lines() {
        let _ = writeln!(content, "out {line}");
    }
    for line in stderr.lines() {
        let _ = writeln!(content, "err {line}");
    }
    recorder.add(label, &content);
}

#[test]
fn event_fields_match_snapshot_and_token_budget() {
    let workspace = Workspace::new();
    workspace.prepare();
    let tcyx = workspace.asset("assets/data/tcyx.ome.zarr");
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let mut recorder = Recorder::new("events");
    let mut capture = |label: &str, arguments: &[&str]| {
        let output = workspace.run_str(arguments);
        assert!(
            output.status.success(),
            "grana {} failed: {}",
            arguments.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = workspace.normalize(&String::from_utf8_lossy(&output.stdout));
        let mut summary = String::new();
        let mut previous = String::new();
        for line in stdout.lines().filter(|line| line.starts_with("event ")) {
            let shape = event_shape(line);
            if shape != previous {
                let _ = writeln!(summary, "{shape}");
                previous = shape;
            }
        }
        recorder.add(label, &summary);
    };
    success(&workspace, &["synthesize", "spec.toml", "out.ome.zarr"]);
    success(
        &workspace,
        &[
            "protocol",
            "init",
            "out.ome.zarr",
            "--preset",
            "spots",
            "--output",
            "protocol.toml",
        ],
    );
    capture(
        "synthesize events",
        &["synthesize", "spec.toml", "second.ome.zarr", "--events"],
    );
    capture(
        "render events",
        &[
            "render",
            &tcyx,
            "out.png",
            "--width",
            "64",
            "--height",
            "64",
            "--frame",
            "0",
            "--jobs",
            "1",
            "--gpu-budget",
            "1024",
            "--memory-budget",
            "1024",
            "--dry-run",
            "--events",
        ],
    );
    capture(
        "analyze events",
        &[
            "analyze",
            "protocol.toml",
            "out.ome.zarr",
            "results",
            "--jobs",
            "1",
            "--dry-run",
            "--events",
        ],
    );
    capture(
        "stitch events",
        &[
            "stitch",
            "tiles",
            "stitched.ome.zarr",
            "1x2",
            "--dry-run",
            "--events",
        ],
    );
    capture(
        "deconvolve events",
        &[
            "deconvolve",
            "data.xml",
            "restored.ome.zarr",
            "--channel",
            "all",
            "--na",
            "0=1.4",
            "--na",
            "1=1.4",
            "--wavelength",
            "0=0.52",
            "--wavelength",
            "1=0.64",
            "--dry-run",
            "--events",
        ],
    );
    capture(
        "project events",
        &[
            "project",
            "build",
            "out.ome.zarr",
            "recipe.toml",
            "project.grana",
            "--dry-run",
            "--events",
        ],
    );
    capture(
        "analyze run events",
        &[
            "analyze",
            "protocol.toml",
            "out.ome.zarr",
            "results-run",
            "--jobs",
            "1",
            "--events",
        ],
    );
    capture(
        "stitch run events",
        &[
            "stitch",
            "tiles",
            "stitched-run.ome.zarr",
            "1x2",
            "--events",
        ],
    );
    recorder.finish(EVENT_SECTION_BUDGET, EVENT_TOTAL_BUDGET, update);
}

fn event_shape(line: &str) -> String {
    let rest = line.strip_prefix("event ").unwrap_or(line);
    let mut parts = rest.split_whitespace();
    let kind = parts.next().unwrap_or_default();
    let tokens = parts.collect::<Vec<_>>();
    if tokens.iter().any(|token| token.contains('=')) {
        let keys = tokens
            .iter()
            .filter_map(|token| token.split_once('=').map(|(key, _)| key))
            .collect::<Vec<_>>()
            .join(",");
        format!("event {kind} keys={keys}")
    } else {
        match tokens.first() {
            Some(value) if kind == "progress" => format!("event {kind} key={value}"),
            Some(value) => format!("event {kind} {value}"),
            None => format!("event {kind}"),
        }
    }
}
