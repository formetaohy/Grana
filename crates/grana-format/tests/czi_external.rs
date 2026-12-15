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

fn czi_file(pixel_type: i32, compression: i32, payload: &[u8], width: u32, height: u32) -> Vec<u8> {
    czi_file_depth(pixel_type, compression, payload, width, height, 1)
}

fn czi_file_depth(
    pixel_type: i32,
    compression: i32,
    payload: &[u8],
    width: u32,
    height: u32,
    depth: i32,
) -> Vec<u8> {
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
    out.extend_from_slice(&compression.to_le_bytes());
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&5i32.to_le_bytes());
    axis(&mut out, b'X', 0, width as i32, width as i32);
    axis(&mut out, b'Y', 0, height as i32, height as i32);
    axis(&mut out, b'C', 0, 1, 1);
    axis(&mut out, b'T', 0, 1, 1);
    axis(&mut out, b'Z', 0, depth, depth);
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
    out.extend_from_slice(&compression.to_le_bytes());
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

fn write_fixture(
    name: &str,
    pixel_type: i32,
    compression: i32,
    payload: &[u8],
    width: u32,
    height: u32,
) -> PathBuf {
    let path = dir(name).join("image.czi");
    std::fs::write(
        &path,
        czi_file(pixel_type, compression, payload, width, height),
    )
    .unwrap();
    path
}

fn write_fixture_depth(
    name: &str,
    pixel_type: i32,
    compression: i32,
    payload: &[u8],
    width: u32,
    height: u32,
    depth: i32,
) -> PathBuf {
    let path = dir(name).join("image.czi");
    std::fs::write(
        &path,
        czi_file_depth(pixel_type, compression, payload, width, height, depth),
    )
    .unwrap();
    path
}

fn read(path: &Path, channel: usize) -> VoxelData {
    let image = Image::open(path, 0).expect("the fixture CZI opens");
    image
        .read_region(0, 0, channel, 0..3, 0..2, 0..1)
        .expect("the fixture region reads")
}

fn read_plane(path: &Path, channel: usize, width: u32, height: u32) -> VoxelData {
    let image = Image::open(path, 0).expect("the fixture CZI opens");
    image
        .read_region(0, 0, channel, 0..width, 0..height, 0..1)
        .expect("the fixture region reads")
}

#[test]
fn bgr24_views_deinterleave_in_rgb_order() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6u8 {
        payload.extend_from_slice(&[10 + index, 100 + index, 200 + index]);
    }
    let path = write_fixture("bgr24", 3, 0, &payload, 3, 2);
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
    let path = write_fixture("bgra32", 9, 0, &payload, 3, 2);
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
    let path = write_fixture("bgr96", 8, 0, &payload, 3, 2);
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

#[test]
fn jpeg_gray8_decodes() {
    ledger();
    let path = write_fixture(
        "jpeg-gray",
        0,
        1,
        include_bytes!("fixtures/czi-jpeg-gray.jpg"),
        6,
        4,
    );
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 1);
    assert_eq!(
        read_plane(&path, 0, 6, 4),
        VoxelData::U8(include_bytes!("fixtures/czi-jpeg-gray.raw").to_vec())
    );
}

#[test]
fn jpeg_bgr24_decodes_in_rgb_order() {
    ledger();
    let path = write_fixture(
        "jpeg-rgb",
        3,
        1,
        include_bytes!("fixtures/czi-jpeg-rgb.jpg"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-jpeg-rgb.raw");
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    for channel in 0..3 {
        let expected = VoxelData::U8(
            raw.as_chunks::<3>()
                .0
                .iter()
                .map(|pixel| pixel[channel])
                .collect::<Vec<u8>>(),
        );
        assert_eq!(read_plane(&path, channel, 6, 4), expected);
    }
}

#[test]
fn jpeg_size_mismatch_fails() {
    ledger();
    let path = write_fixture(
        "jpeg-mismatch",
        0,
        1,
        include_bytes!("fixtures/czi-jpeg-gray.jpg"),
        3,
        2,
    );
    let failed = match Image::open(&path, 0) {
        Ok(image) => image.read_region(0, 0, 0, 0..3, 0..2, 0..1).is_err(),
        Err(_) => true,
    };
    assert!(failed);
}

#[test]
fn lzw_gray16_decodes() {
    ledger();
    let path = write_fixture(
        "lzw-gray16",
        1,
        2,
        include_bytes!("fixtures/czi-lzw-gray16.bin"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-lzw-gray16.raw");
    let expected = VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    );
    assert_eq!(read_plane(&path, 0, 6, 4), expected);
}

#[test]
fn gray32_signed_reads() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6i32 {
        payload.extend_from_slice(&(-1000 + index * 37).to_le_bytes());
    }
    let path = write_fixture("gray32", 12, 0, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 1);
    assert_eq!(
        read_plane(&path, 0, 3, 2),
        VoxelData::I32((0..6i32).map(|index| -1000 + index * 37).collect())
    );
}

#[test]
fn gray64float_reads() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6i32 {
        payload.extend_from_slice(&(10.5 + index as f64).to_le_bytes());
    }
    let path = write_fixture("gray64float", 13, 0, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 1);
    assert_eq!(
        read_plane(&path, 0, 3, 2),
        VoxelData::F64((0..6i32).map(|index| 10.5 + index as f64).collect())
    );
}

#[test]
fn gray64complex_splits_real_and_imaginary_views() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6i32 {
        payload.extend_from_slice(&(10.0 + index as f32).to_le_bytes());
        payload.extend_from_slice(&(100.0 + index as f32).to_le_bytes());
    }
    let path = write_fixture("graycomplex", 10, 0, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 2);
    assert_eq!(
        read_plane(&path, 0, 3, 2),
        VoxelData::F32((0..6i32).map(|index| 10.0 + index as f32).collect())
    );
    assert_eq!(
        read_plane(&path, 1, 3, 2),
        VoxelData::F32((0..6i32).map(|index| 100.0 + index as f32).collect())
    );
}

#[test]
fn bgr192complex_views_pair_rgb_real_and_imaginary() {
    ledger();
    let mut payload = Vec::new();
    for index in 0..6i32 {
        for value in [10.0, 20.0, 30.0, 40.0, 50.0, 60.0] {
            payload.extend_from_slice(&(value + index as f32).to_le_bytes());
        }
    }
    let path = write_fixture("bgrcomplex", 11, 0, &payload, 3, 2);
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 6);
    assert_eq!(
        read_plane(&path, 0, 3, 2),
        VoxelData::F32((0..6i32).map(|index| 50.0 + index as f32).collect())
    );
    assert_eq!(
        read_plane(&path, 1, 3, 2),
        VoxelData::F32((0..6i32).map(|index| 60.0 + index as f32).collect())
    );
    assert_eq!(
        read_plane(&path, 4, 3, 2),
        VoxelData::F32((0..6i32).map(|index| 10.0 + index as f32).collect())
    );
}

#[test]
fn chunked_zstd_gray16_decodes() {
    ledger();
    let path = write_fixture(
        "chunked-zstd",
        1,
        7,
        include_bytes!("fixtures/czi-chunked-zstd-gray16.bin"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-chunked-zstd-gray16.raw");
    let expected = VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    );
    assert_eq!(read_plane(&path, 0, 6, 4), expected);
}

#[test]
fn chunked_lz4_gray16_decodes() {
    ledger();
    let path = write_fixture(
        "chunked-lz4",
        1,
        7,
        include_bytes!("fixtures/czi-chunked-lz4-gray16.bin"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-chunked-lz4-gray16.raw");
    let expected = VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    );
    assert_eq!(read_plane(&path, 0, 6, 4), expected);
}

#[test]
fn chunked_hilo_gray16_decodes() {
    ledger();
    let path = write_fixture(
        "chunked-hilo",
        1,
        7,
        include_bytes!("fixtures/czi-chunked-hilo-gray16.bin"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-chunked-hilo-gray16.raw");
    let expected = VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    );
    assert_eq!(read_plane(&path, 0, 6, 4), expected);
}

#[test]
fn chunked_truncated_stream_fails() {
    ledger();
    let full = include_bytes!("fixtures/czi-chunked-zstd-gray16.bin");
    let path = write_fixture("chunked-truncated", 1, 7, &full[..full.len() / 2], 6, 4);
    let failed = match Image::open(&path, 0) {
        Ok(image) => image.read_region(0, 0, 0, 0..6, 0..4, 0..1).is_err(),
        Err(_) => true,
    };
    assert!(failed);
}

#[test]
fn lossless_jpeg_gray16_decodes() {
    ledger();
    let path = write_fixture(
        "lossless-gray16",
        1,
        3,
        include_bytes!("fixtures/czi-lossless-gray16.jpg"),
        6,
        4,
    );
    let raw = include_bytes!("fixtures/czi-lossless-gray16.raw");
    let expected = VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    );
    assert_eq!(read_plane(&path, 0, 6, 4), expected);
}

#[test]
fn lossless_jpeg_gray8_decodes() {
    ledger();
    let path = write_fixture(
        "lossless-gray8",
        0,
        3,
        include_bytes!("fixtures/czi-lossless-gray8.jpg"),
        6,
        4,
    );
    assert_eq!(
        read_plane(&path, 0, 6, 4),
        VoxelData::U8(include_bytes!("fixtures/czi-lossless-gray8.raw").to_vec())
    );
}

#[test]
fn lossless_jpeg_bgr48_decodes_in_bgr_order() {
    ledger();
    let path = write_fixture(
        "lossless-bgr48",
        4,
        3,
        include_bytes!("fixtures/czi-lossless-bgr48.jpg"),
        3,
        2,
    );
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    assert_eq!(
        read_plane(&path, 0, 3, 2),
        VoxelData::U16((0..6u16).map(|index| 5000 + index * 100).collect())
    );
    assert_eq!(
        read_plane(&path, 1, 3, 2),
        VoxelData::U16((0..6u16).map(|index| 1000 + index * 10).collect())
    );
    assert_eq!(
        read_plane(&path, 2, 3, 2),
        VoxelData::U16((0..6u16).map(|index| 10 + index).collect())
    );
}

#[test]
fn lzw_bgr24_decodes_in_bgr_order() {
    ledger();
    let path = write_fixture(
        "lzw-bgr24",
        3,
        2,
        include_bytes!("fixtures/czi-lzw-bgr24.bin"),
        3,
        2,
    );
    let raw = include_bytes!("fixtures/czi-lzw-bgr24.raw");
    assert_eq!(scenes(&path).expect("the fixture opens")[0].channels(), 3);
    for channel in 0..3 {
        let expected = VoxelData::U8(
            raw.as_chunks::<3>()
                .0
                .iter()
                .map(|pixel| pixel[2 - channel])
                .collect::<Vec<u8>>(),
        );
        assert_eq!(read_plane(&path, channel, 3, 2), expected);
    }
}

#[test]
fn multi_plane_jpeg_family_subblocks_are_refused_by_name() {
    ledger();
    for (name, compression, label) in [
        ("jpeg-depth2", 1, "JPEG"),
        ("lossless-jpeg-depth2", 3, "lossless JPEG"),
        ("jpegxr-depth2", 4, "JPEG XR"),
    ] {
        let path = write_fixture_depth(name, 0, compression, &[0u8; 24], 3, 2, 2);
        let error = match Image::open(&path, 0) {
            Ok(image) => match image.read_region(0, 0, 0, 0..3, 0..2, 0..1) {
                Ok(_) => panic!("the {label} multi-plane subblock must not decode"),
                Err(error) => error,
            },
            Err(error) => error,
        };
        let detail = error.to_string();
        assert!(
            detail.contains("several planes") && detail.contains(label),
            "the {label} rejection names the layout: {detail}"
        );
    }
}
