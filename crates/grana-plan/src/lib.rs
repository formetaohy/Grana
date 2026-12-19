use std::path::Path;

use sha2::{Digest, Sha256};
use thiserror::Error;

const VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the target {path} is a file, but {operation} writes a directory")]
    NotDirectory { operation: String, path: String },
    #[error("the target {path} is a directory, but {operation} writes a file")]
    NotFile { operation: String, path: String },
    #[error("the target {path} lies beneath the file {blocker}")]
    Blocked { path: String, blocker: String },
    #[error("the target {path} is read-only")]
    ReadOnly { path: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Directory,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Create,
    Update,
    Resume,
    UpToDate,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Resume => "resume",
            Self::UpToDate => "up-to-date",
        }
    }

    pub fn of(operation: &str, target: &Path, fingerprint: &str) -> Self {
        if grana_artifact::current(target, operation, fingerprint) {
            Self::UpToDate
        } else if target.exists() {
            Self::Update
        } else {
            Self::Create
        }
    }
}

pub struct Fingerprint {
    hasher: Sha256,
}

impl Fingerprint {
    pub fn new(operation: &str) -> Self {
        let mut hasher = Sha256::new();
        feed(&mut hasher, b"grana-plan");
        feed(&mut hasher, &VERSION.to_le_bytes());
        feed(&mut hasher, env!("CARGO_PKG_VERSION").as_bytes());
        feed(&mut hasher, operation.as_bytes());
        Self { hasher }
    }

    pub fn field(mut self, name: &str, value: impl AsRef<[u8]>) -> Self {
        feed(&mut self.hasher, name.as_bytes());
        feed(&mut self.hasher, value.as_ref());
        self
    }

    pub fn finish(self) -> String {
        let digest = self.hasher.finalize();
        let mut text = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(text, "{byte:02x}");
        }
        text
    }
}

fn feed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

pub fn validate_target(operation: &str, target: &Path, shape: Shape) -> Result<(), Error> {
    if target.exists() {
        let metadata = std::fs::metadata(target).map_err(|error| Error::Blocked {
            path: target.display().to_string(),
            blocker: error.to_string(),
        })?;
        match shape {
            Shape::Directory if !metadata.is_dir() => {
                return Err(Error::NotDirectory {
                    operation: operation.to_string(),
                    path: target.display().to_string(),
                });
            }
            Shape::File if !metadata.is_file() => {
                return Err(Error::NotFile {
                    operation: operation.to_string(),
                    path: target.display().to_string(),
                });
            }
            Shape::Directory | Shape::File => {}
        }
        if metadata.permissions().readonly() {
            return Err(Error::ReadOnly {
                path: target.display().to_string(),
            });
        }
    }
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for ancestor in parent.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let Ok(metadata) = std::fs::metadata(ancestor) else {
            continue;
        };
        if !metadata.is_dir() {
            return Err(Error::Blocked {
                path: target.display().to_string(),
                blocker: ancestor.display().to_string(),
            });
        }
        if metadata.permissions().readonly() {
            return Err(Error::ReadOnly {
                path: ancestor.display().to_string(),
            });
        }
        break;
    }
    Ok(())
}

struct Step {
    label: String,
    detail: String,
}

pub struct Plan {
    operation: String,
    target: String,
    fingerprint: String,
    state: State,
    steps: Vec<Step>,
}

impl Plan {
    pub fn new(operation: &str, target: &Path, fingerprint: String, state: State) -> Self {
        Self {
            operation: operation.to_string(),
            target: target.display().to_string(),
            fingerprint,
            state,
            steps: Vec::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn step(mut self, label: &str, detail: impl Into<String>) -> Self {
        self.steps.push(Step {
            label: label.to_string(),
            detail: detail.into(),
        });
        self
    }

    pub fn event(&self) -> String {
        format!(
            "{} {} {} {} steps={}",
            self.operation,
            self.state.name(),
            self.fingerprint,
            self.target,
            self.steps.len()
        )
    }

    pub fn dry_run(&self) -> String {
        let mut output = format!(
            "plan {}\nfingerprint {}\nstate {}\ntarget {}\n",
            self.operation,
            self.fingerprint,
            self.state.name(),
            self.target
        );
        for (index, step) in self.steps.iter().enumerate() {
            output.push_str(&format!(
                "step {} {} {}\n",
                index + 1,
                step.label,
                step.detail
            ));
        }
        output.push_str("dry-run\n");
        output
    }

    pub fn up_to_date(&self) -> String {
        format!(
            "up to date {} {} {}\n",
            self.operation, self.target, self.fingerprint
        )
    }
}
