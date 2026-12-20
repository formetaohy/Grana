use std::path::Path;

use crate::core::model::CheckReport;
use crate::czi::FORMAT_ID;
use crate::czi::binary::{i32_at, u32_at, u64_at};
use crate::czi::image::Document;
use crate::czi::plane::{Tile, compression_value, pixel_value};
use crate::czi::store::Store;
use crate::validate::{Findings, failed_format_report};

const SUBBLOCK_ID: &[u8] = b"ZISRAWSUBBLOCK";
const SUBBLOCK_HEADER: usize = 80;
const SUBBLOCK_ENTRY: u64 = 48;
const SUBBLOCK_ENTRY_MINIMUM: u64 = 240;
const AXIS_LENGTH: u64 = 20;

pub(crate) fn check(path: &Path) -> CheckReport {
    let mut findings = Findings::new(path, FORMAT_ID);
    findings.performed("CZI header, metadata XML, subblock directory and scene layout parsed");
    let document = match Document::read(path) {
        Ok(document) => document,
        Err(error) => return failed_format_report(path, FORMAT_ID, &error),
    };
    findings.performed(
        "every subblock header and its compressed pixel range lie inside its segment and the file",
    );
    let file_len = document.store.length();
    for (scene_index, scene) in document.scenes.iter().enumerate() {
        for (level_index, level) in scene.levels.iter().enumerate() {
            for plan in level.plans.values() {
                for tile in plan.tiles() {
                    if let Err(detail) = check_tile(&document.store, tile, file_len) {
                        findings.error(
                            "bad_subblock",
                            format!(
                                "scene {scene_index} level {level_index} subblock at {}: {detail}",
                                tile.position
                            ),
                            Some(tile.position),
                        );
                    }
                }
            }
        }
    }
    findings.finish()
}

fn check_tile(store: &Store, tile: &Tile, file_len: u64) -> Result<(), String> {
    let header = store
        .read(tile.position, SUBBLOCK_HEADER)
        .map_err(|error| error.to_string())?;
    if !header.starts_with(SUBBLOCK_ID) {
        return Err("the segment is not a ZISRAWSUBBLOCK".to_string());
    }
    let metadata =
        u32_at(&header, 32).ok_or_else(|| "the subblock header is truncated".to_string())?;
    let data_size = u64_at(&header, 40)
        .filter(|size| *size > 0)
        .ok_or_else(|| "the subblock header holds no pixel data".to_string())?;
    let axes = i32_at(&header, 76)
        .filter(|count| *count > 0)
        .ok_or_else(|| "the subblock header has no axis count".to_string())?;
    let pixel = i32_at(&header, SUBBLOCK_ENTRY as usize + 2)
        .ok_or_else(|| "the subblock header is truncated".to_string())?;
    let compression = i32_at(&header, SUBBLOCK_ENTRY as usize + 18)
        .ok_or_else(|| "the subblock header is truncated".to_string())?;
    if pixel != pixel_value(tile.pixel) || compression != compression_value(tile.compression) {
        return Err("the subblock disagrees with its directory entry".to_string());
    }
    let entry = 32u64
        .checked_add(u64::from(axes as u32).saturating_mul(AXIS_LENGTH))
        .ok_or_else(|| "the subblock axis table overflows".to_string())?;
    let body = u64_at(&header, 24)
        .filter(|size| *size > 0)
        .or_else(|| u64_at(&header, 16))
        .ok_or_else(|| "the subblock segment has no body".to_string())?;
    let limit = tile
        .position
        .checked_add(SUBBLOCK_ENTRY)
        .and_then(|start| start.checked_add(body))
        .ok_or_else(|| "the subblock segment overflows".to_string())?;
    let payload = tile
        .position
        .checked_add(SUBBLOCK_ENTRY + SUBBLOCK_ENTRY_MINIMUM.max(entry) + u64::from(metadata))
        .ok_or_else(|| "the subblock payload offset overflows".to_string())?;
    if limit > file_len || payload.checked_add(data_size).is_none_or(|end| end > limit) {
        return Err(format!(
            "the pixel data lies past the end of its segment or the {file_len}-byte file (truncated)"
        ));
    }
    Ok(())
}
