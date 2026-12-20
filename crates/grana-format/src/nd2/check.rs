use std::path::Path;

use crate::core::model::CheckReport;
use crate::nd2::FORMAT_ID;
use crate::nd2::container::{Container, header};
use crate::nd2::image::Document;
use crate::validate::{Findings, failed_format_report};

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed("ND2 file signature, chunk map, image attributes and frame layout parsed");
    let document = match Document::open(path) {
        Ok(document) => document,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    let file_len = document.store.length();
    if let Some(legacy) = &document.legacy {
        findings.performed("every legacy JPEG 2000 codestream lies inside the file");
        for (index, (offset, length)) in legacy.codestreams.iter().enumerate() {
            if offset.checked_add(*length).is_none_or(|end| end > file_len) {
                findings.error(
                    "truncated",
                    format!(
                        "legacy codestream {index} runs past the end of the {file_len}-byte file"
                    ),
                    Some(*offset),
                );
            }
        }
        return findings.finish();
    }
    findings.performed("every chunk header and payload lies inside the file");
    findings.performed("every frame chunk ImageDataSeq|N! is present");
    let container = match Container::open(&document.store) {
        Ok(container) => container,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    for entry in &container.entries {
        match header(&document.store, entry.chunk_offset) {
            Ok(found) => {
                if found.name != entry.name {
                    findings.error(
                        "chunk_map_mismatch",
                        format!(
                            "the chunk map says '{}' but the chunk at {} is '{}'",
                            entry.name, entry.chunk_offset, found.name
                        ),
                        Some(entry.chunk_offset),
                    );
                } else if found
                    .payload_offset
                    .checked_add(found.data_len)
                    .is_none_or(|end| end > file_len)
                {
                    findings.error(
                        "truncated",
                        format!(
                            "chunk '{}' extends past the end of the {file_len}-byte file",
                            entry.name
                        ),
                        Some(entry.chunk_offset),
                    );
                } else if let Some(frame) = entry
                    .name
                    .strip_prefix("ImageDataSeq|")
                    .and_then(|rest| rest.strip_suffix('!'))
                    .and_then(|text| text.parse::<u32>().ok())
                {
                    let need = match document.compression {
                        0 => document.frame_bytes as u64 + 8,
                        2 => 8,
                        _ => 0,
                    };
                    if need > 0 && found.data_len < need {
                        findings.error(
                            "truncated",
                            format!(
                                "frame {frame} holds {} bytes and its geometry needs {need}",
                                found.data_len
                            ),
                            Some(entry.chunk_offset),
                        );
                    }
                }
            }
            Err(error) => findings.error(
                "bad_chunk",
                format!(
                    "chunk '{}' at {} cannot be read: {error}",
                    entry.name, entry.chunk_offset
                ),
                Some(entry.chunk_offset),
            ),
        }
    }
    let expected = document.layout.frame_count();
    for frame in 0..expected {
        if !document.frame_chunks.contains_key(&frame) {
            findings.error(
                "missing_frame",
                format!("frame chunk ImageDataSeq|{frame}! is missing"),
                None,
            );
        }
    }
    findings.finish()
}
