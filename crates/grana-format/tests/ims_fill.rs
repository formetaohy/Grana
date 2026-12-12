use std::path::PathBuf;

use grana_format::ims::Image;
use grana_volume::VoxelData;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn read_fixture(name: &str) -> Vec<u16> {
    let path = fixture(name);
    let image = Image::open(&path, 0).expect("the sparse fixture opens");
    match image
        .read_region(0, 0, 0, 0..64, 0..64, 0..1)
        .expect("the sparse fixture reads")
    {
        VoxelData::U16(values) => values,
        other => panic!("the sparse fixture holds u16 voxels, not {other:?}"),
    }
}

fn expected(fill: u16) -> Vec<u16> {
    let mut values = vec![fill; 64 * 64];
    for y in 0..32usize {
        for x in 0..32usize {
            values[y * 64 + x] = (100 + y + x) as u16;
        }
    }
    for y in 32..64usize {
        for x in 32..64usize {
            values[y * 64 + x] = 777;
        }
    }
    values
}

#[test]
fn missing_chunks_read_as_the_fill_value() {
    let values = read_fixture("sparse-fill.ims");
    assert_eq!(values, expected(4242));
    assert_eq!(
        values[32 * 64],
        4242,
        "an unwritten row reads as the fill value"
    );
}

#[test]
fn missing_chunks_read_as_the_big_endian_fill_value() {
    let values = read_fixture("sparse-fill-be.ims");
    assert_eq!(values, expected(4242));
}

#[test]
fn missing_chunks_without_a_fill_value_read_as_zero() {
    let values = read_fixture("sparse-nofill.ims");
    assert_eq!(values, expected(0));
}

#[test]
fn missing_chunks_survive_repeated_reads_through_the_chunk_cache() {
    let path = fixture("sparse-fill.ims");
    let image = Image::open(&path, 0).expect("the sparse fixture opens");
    for _ in 0..3 {
        let values = match image
            .read_region(0, 0, 0, 0..64, 0..64, 0..1)
            .expect("the sparse fixture reads again")
        {
            VoxelData::U16(values) => values,
            other => panic!("the sparse fixture holds u16 voxels, not {other:?}"),
        };
        assert_eq!(values, expected(4242));
    }
}
