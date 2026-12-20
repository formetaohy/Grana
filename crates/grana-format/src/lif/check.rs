use std::path::Path;

use crate::core::model::CheckReport;
use crate::lif::FORMAT_ID;
use crate::lif::geometry::bytes_needed;
use crate::lif::image::Document;
use crate::validate::{Findings, failed_format_report};

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings
        .performed("LIF container header, XML metadata, memory blocks and referenced files parsed");
    let document = match Document::open(path) {
        Ok(document) => document,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    findings.performed("every exposed scene's pixel storage holds the bytes its geometry needs");
    for (index, exposed) in document.exposed.iter().enumerate() {
        let node = &document.nodes[exposed.entry];
        if node.flim.is_some() {
            findings.warning(
                "unsupported",
                format!(
                    "scene {index} '{}' stores FALCON FLIM/TCSPC raw photon data, which grana does not decode",
                    node.path
                ),
                None,
            );
            continue;
        }
        let Some(geometry) = document.geometries[exposed.entry].as_ref() else {
            continue;
        };
        let needed = bytes_needed(node, geometry.fmt.stored_bytes);
        match document.sources[exposed.entry].as_ref() {
            None => findings.error(
                "missing_member",
                format!(
                    "scene {index} '{}' references memory block {} which is not stored in the file or its sidecar",
                    node.path, node.memory_block_id
                ),
                None,
            ),
            Some(source) => {
                let held = source.len();
                if held < needed {
                    findings.error(
                        "truncated",
                        format!(
                            "scene {index} '{}' needs {needed} bytes but its pixel storage holds {held}",
                            node.path
                        ),
                        None,
                    );
                }
            }
        }
    }
    findings.finish()
}
