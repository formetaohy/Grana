use std::path::{Path, PathBuf};
use std::process::Command;

static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Workspace {
    root: PathBuf,
    repo: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let root = std::env::temp_dir().join(format!(
            "grana-plate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root, repo }
    }

    fn asset(&self, relative: &str) -> String {
        self.repo.join(relative).display().to_string()
    }

    fn run(&self, arguments: &[String]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_grana"))
            .args(arguments)
            .current_dir(&self.root)
            .env("NO_COLOR", "1")
            .output()
            .unwrap()
    }

    fn run_str(&self, arguments: &[&str]) -> std::process::Output {
        self.run(
            &arguments
                .iter()
                .map(|argument| (*argument).to_string())
                .collect::<Vec<_>>(),
        )
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| format!("{}: {error}", path.display()))
}

fn find_result(folder: &Path) -> Option<PathBuf> {
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        if folder.join("result.toml").is_file() {
            return Some(folder);
        }
        for entry in std::fs::read_dir(&folder).ok()?.filter_map(Result::ok) {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(entry.path());
            }
        }
    }
    None
}

#[test]
fn plate_overview_and_analysis_trace_wells() {
    let workspace = Workspace::new();
    let hcs = workspace.asset("assets/data/hcs/opera_zenodo7841360");
    for (name, layout, magic) in [
        ("overview.png", "well", &[0x89u8, b'P', b'N', b'G'][..]),
        ("overview.svg", "field", b"<?xml"),
        ("overview.pdf", "well", b"%PDF"),
    ] {
        let output = workspace.path(name);
        let output_text = output.display().to_string();
        let run = workspace.run_str(&[
            "render",
            &hcs,
            &output_text,
            "--layout",
            layout,
            "--width",
            "64",
            "--height",
            "64",
        ]);
        assert!(run.status.success(), "{}", text(&run));
        let bytes = std::fs::read(&output).unwrap();
        assert!(bytes.starts_with(magic), "{name} has the wrong header");
        let verify = workspace.run_str(&["verify", &output_text]);
        assert!(verify.status.success(), "{}", text(&verify));
    }

    let protocol = workspace.asset("assets/quality/protocols/labels-plate.toml");
    let plate = workspace.asset("assets/data/plate_labels.ome.zarr");
    let results = workspace.path("results");
    let results_text = results.display().to_string();
    let run = workspace.run_str(&["analyze", &protocol, &plate, &results_text, "--jobs", "1"]);
    assert!(run.status.success(), "{}", text(&run));
    let summary = read(&results.join("summary.csv"));
    assert!(
        summary.starts_with("dataset,group,plate,well,row,column,field,status,objects,detail\n"),
        "{summary}"
    );
    assert!(summary.contains(",plate_labels,B03,0,0,0,ok,"), "{summary}");
    let plate_csv = read(&results.join("plate.csv"));
    assert!(
        plate_csv.starts_with(
            "plate,well,row,column,set_key,set,kind,fields,ok,resumed,failed,images,objects,"
        ),
        "{plate_csv}"
    );
    assert!(plate_csv.contains("plate_labels,B03,0,0,nuclei,Nuclei,Surfaces,1,1,0,0,1,1497,"));
    let overview = std::fs::read(results.join("plate-overview.png")).unwrap();
    assert_eq!(&overview[..4], &[0x89, b'P', b'N', b'G']);
    let html = read(&results.join("report.html"));
    assert!(
        html.contains("plate-panel"),
        "the report lacks the plate panel"
    );
    assert!(
        html.contains("data-pager"),
        "the report lacks the plate pager"
    );
    assert!(html.contains("data-select"));
    assert!(html.contains("plate.csv"));
    assert!(html.contains("data:image/png;base64,"));
    assert!(html.contains(">plate_labels<"));
    assert!(html.contains(">B03<"));
    assert!(html.contains(">1497<"));
    assert!(html.contains("all wells and fields"));
    assert!(html.contains("1 of 1"));
    assert!(html.contains("<option value=\"0\">B03</option>"));
    let pdf = std::fs::read(results.join("report.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let verify = workspace.run_str(&["verify", &results_text]);
    assert!(verify.status.success(), "{}", text(&verify));
    let inspect = workspace.run_str(&["inspect", &results_text]);
    assert!(inspect.status.success(), "{}", text(&inspect));
    let inspect_text = text(&inspect);
    assert!(inspect_text.contains("well  row  column  field"));
    assert!(inspect_text.contains("plate_labels  B03   0    0       0"));
    assert!(
        inspect_text.contains("plate layout per well, selection all wells and fields, fields 1/1")
    );
    assert!(inspect_text.contains("plate-overview.png"));
    let query = workspace.run_str(&[
        "query",
        &results_text,
        "--table",
        "summary",
        "--where",
        "well=B03",
        "--columns",
        "well,objects",
    ]);
    assert!(query.status.success(), "{}", text(&query));
    assert_eq!(
        String::from_utf8_lossy(&query.stdout),
        "well,objects\nB03,1497\n"
    );
    let folder = find_result(&results).expect("the analysis wrote a result folder");
    let result = workspace.run_str(&["inspect", &folder.display().to_string()]);
    assert!(result.status.success(), "{}", text(&result));
    assert!(text(&result).contains("plate plate_labels, well B03, row 0, column 0, field 0"));
    let filtered = workspace.run_str(&[
        "analyze",
        &protocol,
        &plate,
        "filtered",
        "--well",
        "B03",
        "--field",
        "0",
        "--dry-run",
    ]);
    assert!(filtered.status.success(), "{}", text(&filtered));
    let missing = workspace.run_str(&[
        "analyze",
        &protocol,
        &plate,
        "filtered",
        "--well",
        "C07",
        "--dry-run",
    ]);
    assert!(!missing.status.success());
    assert!(text(&missing).contains("hint adjust --well or --field"));
    let filtered = workspace.run_str(&[
        "analyze",
        &protocol,
        &plate,
        "filtered-results",
        "--well",
        "B03",
        "--field",
        "0",
        "--layout",
        "field",
        "--jobs",
        "1",
    ]);
    assert!(filtered.status.success(), "{}", text(&filtered));
    let filtered_html = read(&workspace.path("filtered-results").join("report.html"));
    assert!(
        filtered_html.contains(">field<"),
        "the report misses its layout chip"
    );
    assert!(filtered_html.contains("per field"));
    assert!(filtered_html.contains("wells B03, field 1"));
    assert!(filtered_html.contains("<option value=\"0\">B03 · field 1</option>"));
    let filtered_inspect = workspace.run_str(&["inspect", "filtered-results"]);
    assert!(
        filtered_inspect.status.success(),
        "{}",
        text(&filtered_inspect)
    );
    let filtered_text = text(&filtered_inspect);
    assert!(
        filtered_text.contains("plate layout per field, selection wells B03, field 1, fields 1/1"),
        "{filtered_text}"
    );
}
