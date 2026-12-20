//! Error type and the exit-code contract.
//!
//! Exit codes are part of the public interface (agents branch on them):
//! 0 ok · 1 error · 2 usage · 3 unknown/unsupported format · 4 corrupt or truncated ·
//! 5 I/O · 6 known format but unsupported feature.

use std::path::PathBuf;

/// What to do about a usage error, from the kind of mistake its message describes.
fn usage_hint(message: &str) -> &'static str {
    let m = message.to_ascii_lowercase();
    if m.contains("the output name `") {
        "Name the output with the extension of the format you want (.ome.tiff, .ome.zarr, .mzML, .csv, .parquet, .arrow, .nwb, .jdx, .asm.json, .rdml), or set the format explicitly."
    } else if m.contains("--overwrite") {
        "Choose another output path, or pass --overwrite to replace that file (the input is never modified)."
    } else if m.contains(crate::core::output::OUTPUT_IS_INPUT) {
        "Choose an output path that is not one of the input files; Grana writes new files next to the raw data and never replaces it."
    } else if m.contains("out of range: use") {
        "Use a value inside the range the message gives."
    } else if m.contains("select") {
        "Selections are zero-based and repeatable: `c=0`, `z=1-3`, `t=0,2`; `grana inspect FILE` gives each image's size_c, size_z and size_t."
    } else if [
        "out of range",
        "does not exist",
        "past the end",
        "no such",
        "not found",
    ]
    .iter()
    .any(|k| m.contains(k))
    {
        "Indices are zero-based; `grana inspect FILE` lists the images, traces (sweep_count, sample_count), tables (row_count) and spectra the file holds."
    } else {
        "Check the arguments with `grana help <command>`; `grana inspect FILE` shows what the file holds."
    }
}

/// What to do about an unexpected failure.
fn other_hint(message: &str) -> &'static str {
    let m = message.to_ascii_lowercase();
    if m.contains("read-back") || m.contains("read back") || m.contains("verif") {
        "The output was written to a temporary file that failed verification, so nothing was kept; check free disk space and the output directory, then rerun."
    } else {
        "Unexpected failure: report it with `grana --version` and the output of `grana inspect FILE`."
    }
}

/// Added to the message when a reader matched only the file's extension and could not open it.
pub(crate) const EXTENSION_ONLY: &str = "only the file extension matched this format";

/// The hint for such a failure.
pub(crate) const EXTENSION_ONLY_HINT: &str = "The file's first bytes do not look like this format, only its extension does: it may be another kind of file with the same extension, or damaged from the start. `grana inspect FILE` shows what was detected.";

/// Readers put this phrase in the message when a file that a multi-file data set lists is not
/// there (an OME-TIFF member, an NDPI set's NDPI, a MetaMorph `.nd` file).
pub const MISSING_MEMBER: &str = "of the data set is missing";

/// The hint for such a failure.
pub(crate) const MISSING_MEMBER_HINT: &str = "A file this data set lists is not next to the file you opened. Copy the whole data set (the file you opened and every file it names) into one folder, keeping the names; `grana validate FILE` reports what is missing.";

/// Result alias used throughout `Grana`.
pub type Result<T> = std::result::Result<T, Error>;

/// Every failure `Grana` can report. Each variant maps to a stable string code
/// (for JSON) and an exit code (for shells).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file does not match any supported format's signature.
    #[error("unrecognized file format: {path}")]
    UnknownFormat {
        /// The file that was not recognised.
        path: PathBuf,
    },

    /// The format is known but this file uses a feature we do not decode yet.
    #[error("{format}: unsupported feature: {feature}")]
    Unsupported {
        /// Format id (or command) that reported it.
        format: &'static str,
        /// What is not supported.
        feature: String,
        /// What the caller can do instead.
        hint: Option<String>,
    },

    /// The file violates its own format's invariants (truncation, bad offsets, ...).
    #[error("{format}: corrupt file: {detail}")]
    Corrupt {
        /// Format id that reported it.
        format: &'static str,
        /// What is wrong.
        detail: String,
        /// Byte offset of the problem, when known.
        offset: Option<u64>,
    },

    /// Bad arguments or an impossible request (e.g. plane index out of range).
    #[error("usage error: {0}")]
    Usage(String),

    /// Operating-system I/O failure.
    #[error("I/O error on {path}: {source}")]
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// The operating-system error.
        #[source]
        source: std::io::Error,
    },

    /// Anything else.
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// Stable machine-readable code for the JSON envelope.
    pub fn code(&self) -> &'static str {
        match self {
            Error::UnknownFormat { .. } => "unknown_format",
            Error::Unsupported { .. } => "unsupported_feature",
            Error::Corrupt { .. } => "corrupt_file",
            Error::Usage(_) => "usage",
            Error::Io { .. } => "io",
            Error::Other(_) => "error",
        }
    }

    /// Process exit code for this error.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::Other(_) => 1,
            Error::Usage(_) => 2,
            Error::UnknownFormat { .. } => 3,
            Error::Corrupt { .. } => 4,
            Error::Io { .. } => 5,
            Error::Unsupported { .. } => 6,
        }
    }

    /// A suggestion the caller (human or agent) can act on.
    pub fn hint(&self) -> Option<String> {
        match self {
            Error::UnknownFormat { path } if path.is_dir() => Some(
                "This folder is not a data set that one reader opens as a whole: name a file in it, or run `grana analyze` with a protocol to process every file of the folder.".into(),
            ),
            Error::UnknownFormat { path } => {
                let name = path.file_name().map(|n| n.to_string_lossy());
                Some(match name.as_deref().and_then(|n| n.strip_prefix("._")) {
                    Some(data) if !data.is_empty() => format!(
                        "This is a macOS AppleDouble file: Finder metadata that macOS writes next to `{data}`, not data. Open `{data}` instead, and skip `._*` files."
                    ),
                    _ => "No reader recognised the file's first bytes, so a matching extension alone is not enough: the file may be another kind of file with the same extension, a format not yet implemented, or a renamed export. `grana inspect FILE` reports the format when one is recognised.".into(),
                })
            }
            Error::Unsupported { hint, .. } => hint.clone(),
            Error::Corrupt { detail, .. } if detail.contains(EXTENSION_ONLY) => {
                Some(EXTENSION_ONLY_HINT.into())
            }
            Error::Corrupt { detail, .. } if detail.contains(MISSING_MEMBER) => {
                Some(MISSING_MEMBER_HINT.into())
            }
            Error::Corrupt { .. } => Some(
                "Run `grana validate <file>` for a full integrity report. The file may be truncated by an interrupted acquisition or copy."
                    .into(),
            ),
            Error::Io { source, .. } if source.kind() == std::io::ErrorKind::IsADirectory => Some(
                "This is a folder and the command takes one file: name a file in it, or run `grana analyze` with a protocol to process every file of the folder.".into(),
            ),
            Error::Io { .. } => Some("Check that the path exists and is readable.".into()),
            Error::Usage(m) => Some(usage_hint(m).into()),
            Error::Other(m) => Some(other_hint(m).into()),
        }
    }

    /// Convenience constructor for I/O errors carrying the path.
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }

    /// Convenience constructor for corruption findings.
    pub fn corrupt(format: &'static str, detail: impl Into<String>) -> Self {
        Error::Corrupt {
            format,
            detail: detail.into(),
            offset: None,
        }
    }

    /// Convenience constructor for corruption findings at a known byte offset.
    pub fn corrupt_at(format: &'static str, offset: u64, detail: impl Into<String>) -> Self {
        Error::Corrupt {
            format,
            detail: detail.into(),
            offset: Some(offset),
        }
    }

    /// Convenience constructor for unsupported features.
    pub fn unsupported(
        format: &'static str,
        feature: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Error::Unsupported {
            format,
            feature: feature.into(),
            hint: Some(hint.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REMOVED: [&str; 6] = [
        "grana info",
        "grana check",
        "grana batch",
        "grana self formats",
        "--json",
        "grana-ops",
    ];

    fn assert_current(hint: &str) {
        for removed in REMOVED {
            assert!(!hint.contains(removed), "hint mentions {removed}: {hint}");
        }
        assert!(
            hint.contains("grana inspect")
                || hint.contains("grana validate")
                || hint.contains("grana analyze"),
            "hint names no current command: {hint}"
        );
    }

    #[test]
    fn hints_name_current_commands_instead_of_removed_ones() {
        let hints = [
            Error::Usage("select plane out of range".into())
                .hint()
                .unwrap(),
            Error::Usage("plane index out of range".into())
                .hint()
                .unwrap(),
            Error::Usage("something else".into()).hint().unwrap(),
            Error::Other("unexpected failure".into()).hint().unwrap(),
            Error::UnknownFormat {
                path: PathBuf::from("unknown.bin"),
            }
            .hint()
            .unwrap(),
            Error::UnknownFormat {
                path: PathBuf::from("."),
            }
            .hint()
            .unwrap(),
            Error::corrupt("tiff", format!("bad header; {EXTENSION_ONLY}"))
                .hint()
                .unwrap(),
            Error::corrupt("tiff", format!("member {MISSING_MEMBER}"))
                .hint()
                .unwrap(),
            Error::corrupt("tiff", "truncated").hint().unwrap(),
            Error::io(
                PathBuf::from("folder"),
                std::io::Error::new(std::io::ErrorKind::IsADirectory, "folder"),
            )
            .hint()
            .unwrap(),
            EXTENSION_ONLY_HINT.to_string(),
            MISSING_MEMBER_HINT.to_string(),
        ];
        for hint in &hints {
            assert_current(hint);
        }
        assert!(hints[0].contains("grana inspect"));
        assert!(hints[1].contains("grana inspect"));
        assert!(hints[2].contains("grana inspect"));
        assert!(hints[3].contains("grana inspect"));
        assert!(hints[4].contains("grana inspect"));
        assert!(hints[5].contains("grana analyze"));
        assert!(hints[6].contains("grana inspect"));
        assert!(hints[7].contains("grana validate"));
        assert!(hints[8].contains("grana validate"));
        assert!(hints[9].contains("grana analyze"));
    }
}
