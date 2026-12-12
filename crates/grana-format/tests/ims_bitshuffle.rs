use std::path::PathBuf;

use grana_format::ims::Image;
use grana_volume::VoxelData;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn pattern(width: u32, height: u32) -> Vec<u16> {
    let mut values = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            values.push((1000 + (y / 8) * 16 + (x / 8) * 16 + (x % 8)) as u16);
        }
    }
    values
}

fn read_fixture(name: &str, width: u32, height: u32) -> VoxelData {
    let path = fixture(name);
    let image = Image::open(&path, 0).expect("the bitshuffle fixture opens");
    image
        .read_region(0, 0, 0, 0..width, 0..height, 0..1)
        .expect("the bitshuffle fixture reads")
}

#[test]
fn plain_bitshuffle_chunks_decode() {
    assert_eq!(
        read_fixture("bitshuffle-plain.ims", 32, 32),
        VoxelData::U16(pattern(32, 32))
    );
}

#[test]
fn odd_bitshuffle_chunks_decode() {
    assert_eq!(
        read_fixture("bitshuffle-odd.ims", 30, 30),
        VoxelData::U16(pattern(30, 30))
    );
}

#[test]
fn lz4_bitshuffle_chunks_decode() {
    assert_eq!(
        read_fixture("bitshuffle-lz4.ims", 32, 32),
        VoxelData::U16(pattern(32, 32))
    );
    assert_eq!(
        read_fixture("bitshuffle-lz4.ims", 32, 32),
        read_fixture("bitshuffle-plain.ims", 32, 32)
    );
}

#[test]
fn lz4_odd_bitshuffle_chunks_decode() {
    assert_eq!(
        read_fixture("bitshuffle-lz4odd.ims", 33, 33),
        VoxelData::U16(pattern(33, 33))
    );
}

#[test]
fn zstd_bitshuffle_chunks_decode() {
    assert_eq!(
        read_fixture("bitshuffle-zstd.ims", 33, 33),
        VoxelData::U16(pattern(33, 33))
    );
}

#[test]
fn zstd_filter_chunks_decode() {
    assert_eq!(
        read_fixture("zstd-filter.ims", 32, 32),
        VoxelData::U16(pattern(32, 32))
    );
}
