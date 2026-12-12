use std::path::{Path, PathBuf};

use grana_format::czi::{Image, scenes};
use grana_volume::VoxelData;

fn ledger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn segment(out: &mut Vec<u8>, id: &[u8; 16], body: usize) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body as i64).to_le_bytes());
    out.extend_from_slice(&(body as i64).to_le_bytes());
}

fn axis(out: &mut Vec<u8>, code: u8, start: i32, size: i32, stored: i32) {
    out.push(code);
    out.extend_from_slice(&[0, 0, 0]);
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&stored.to_le_bytes());
}

fn czi_file(pixel_type: i32, payload: &[u8], width: u32, height: u32) -> Vec<u8> {
    let header_body = 256usize;
    let directory_at = 32 + header_body;
    let directory_body = 1024usize;
    let subblock_at = directory_at + 32 + directory_body;
    let mut out = Vec::new();
    segment(&mut out, b"ZISRAWFILE\x00\x00\x00\x00\x00\x00", header_body);
    out.extend_from_slice(&1i64.to_le_bytes());
    out.resize(32 + 52, 0);
    out.extend_from_slice(&(directory_at as i64).to_le_bytes());
    out.extend_from_slice(&0i64.to_le_bytes());
    out.resize(32 + header_body, 0);
    assert_eq!(out.len(), directory_at);
    segment(&mut out, b"ZISRAWDIRECTORY\x00", directory_body);
    out.extend_from_slice(&1i32.to_le_bytes());
    out.resize(directory_at + 32 + 128, 0);
    out.extend_from_slice(b"DV");
    out.extend_from_slice(&pixel_type.to_le_bytes());
    out.extend_from_slice(&(subblock_at as i64).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&5i32.to_le_bytes());
    axis(&mut out, b'X', 0, width as i32, width as i32);
    axis(&mut out, b'Y', 0, height as i32, height as i32);
    axis(&mut out, b'C', 0, 1, 1);
    axis(&mut out, b'T', 0, 1, 1);
    axis(&mut out, b'Z', 0, 1, 1);
    out.resize(directory_at + 32 + directory_body, 0);
    assert_eq!(out.len(), subblock_at);
    let subblock_body = 288 + payload.len() - 32;
    segment(&mut out, b"ZISRAWSUBBLOCK\x00\x00", subblock_body);
    out.resize(subblock_at + 32, 0);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.resize(subblock_at + 40, 0);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.resize(subblock_at + 48, 0);
    out.extend_from_slice(&[0; 2]);
    out.extend_from_slice(&pixel_type.to_le_bytes());
    out.resize(subblock_at + 66, 0);
    out.extend_from_slice(&0i32.to_le_bytes());
    out.resize(subblock_at + 76 - 4, 0);
    out.resize(subblock_at + 76, 0);
    out.extend_from_slice(&5i32.to_le_bytes());
    out.resize(subblock_at + 288, 0);
    out.extend_from_slice(payload);
    out
}

fn dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-czi-{name}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn write_fixture(name: &str, pixel_type: i32, payload: &[u8], width: u32, height: u32) -> PathBuf {
    let path = dir(name).join("image.czi");
    std::fs::write(&path, czi_file(pixel_type, payload, width, height)).unwrap();
    path
}

fn read(path: &Path, channel: usize) -> VoxelData {
    let image = Image::open(path, 0).expect("the fixture CZI opens");
    image
        .read_region(0, 0, channel, 0..3, 0..2, 0..1)
        .expect("the fixture region reads")
}

#[test]
fn bgr24_views_deinterleave_in_rgb_order() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6u8 {
        payload.extend_from_slice(&[10 + index, 100 + index, 200 + index]);
    }
    let path = write_fixture("bgr24", 3, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    assert_eq!(
        read(&path, 0),
        VoxelData::U8((0..6u8).map(|index| 200 + index).collect())
    );
    assert_eq!(
        read(&path, 1),
        VoxelData::U8((0..6u8).map(|index| 100 + index).collect())
    );
    assert_eq!(
        read(&path, 2),
        VoxelData::U8((0..6u8).map(|index| 10 + index).collect())
    );
}

#[test]
fn bgra32_drops_alpha_and_pairs_rgb() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6u8 {
        payload.extend_from_slice(&[10 + index, 100 + index, 200 + index, 99]);
    }
    let path = write_fixture("bgra32", 9, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    assert_eq!(
        read(&path, 0),
        VoxelData::U8((0..6u8).map(|index| 200 + index).collect())
    );
    assert_eq!(
        read(&path, 2),
        VoxelData::U8((0..6u8).map(|index| 10 + index).collect())
    );
}

#[test]
fn bgr96float_views_deinterleave_in_rgb_order() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6i32 {
        for value in [
            10.0 + index as f32,
            100.0 + index as f32,
            200.0 + index as f32,
        ] {
            payload.extend_from_slice(&value.to_le_bytes());
        }
    }
    let path = write_fixture("bgr96", 8, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    assert_eq!(
        read(&path, 0),
        VoxelData::F32((0..6i32).map(|index| 200.0 + index as f32).collect())
    );
    assert_eq!(
        read(&path, 2),
        VoxelData::F32((0..6i32).map(|index| 10.0 + index as f32).collect())
    );
}
