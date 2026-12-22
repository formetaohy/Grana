use std::path::PathBuf;

use crate::app::bench::report::BenchReport;

pub fn machine_class() -> String {
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    format!(
        "{}-{}-{cores}t",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn safe(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

pub struct BaselineStore {
    root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub kind: String,
    pub target: String,
    pub path: PathBuf,
}

impl BaselineStore {
    pub fn default_store() -> Result<Self, String> {
        let data =
            grana_base::dir::data().ok_or_else(|| "no data directory is assigned".to_string())?;
        Ok(Self {
            root: data.join("bench").join("baselines"),
        })
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn path(&self, machine: &str, kind: &str) -> Result<PathBuf, String> {
        if !safe(machine) {
            return Err(format!(
                "the machine class `{machine}` is not a path component"
            ));
        }
        if !safe(kind) {
            return Err(format!(
                "the benchmark kind `{kind}` is not a path component"
            ));
        }
        Ok(self.root.join(machine).join(format!("{kind}.toml")))
    }

    pub fn save(&self, report: &BenchReport) -> Result<PathBuf, String> {
        let path = self.path(&report.machine, &report.kind)?;
        report.write(&path)?;
        Ok(path)
    }

    pub fn load(&self, machine: &str, kind: &str) -> Result<Option<BenchReport>, String> {
        let path = self.path(machine, kind)?;
        if !path.is_file() {
            return Ok(None);
        }
        BenchReport::read(&path).map(Some)
    }

    pub fn list(&self, machine: &str) -> Result<Vec<Stored>, String> {
        if !safe(machine) {
            return Err(format!(
                "the machine class `{machine}` is not a path component"
            ));
        }
        let directory = self.root.join(machine);
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(format!("failed to read {}: {error}", directory.display()));
            }
        };
        let mut stored = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("toml") {
                continue;
            }
            let report = BenchReport::read(&path)?;
            stored.push(Stored {
                kind: report.kind,
                target: report.target,
                path,
            });
        }
        stored.sort_by(|left, right| left.kind.cmp(&right.kind));
        Ok(stored)
    }
}
