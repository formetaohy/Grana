use std::path::PathBuf;

use grana_format::tiff::Image;
use grana_volume::VoxelData;

fn ledger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

fn dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-tiff-{name}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn entry(out: &mut Vec<u8>, tag: u16, kind: u16, value: u32) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
}

fn tiff(
    width: u32,
    height: u32,
    bits: u16,
    compression: u16,
    photometric: u16,
    samples: u16,
    strip: &[u8],
) -> Vec<u8> {
    const COUNT: usize = 10;
    let strip_offset = (8 + 2 + COUNT * 12 + 4) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(COUNT as u16).to_le_bytes());
    entry(&mut out, 256, 4, width);
    entry(&mut out, 257, 4, height);
    entry(&mut out, 258, 3, u32::from(bits));
    entry(&mut out, 259, 3, u32::from(compression));
    entry(&mut out, 262, 3, u32::from(photometric));
    entry(&mut out, 273, 4, strip_offset);
    entry(&mut out, 277, 3, u32::from(samples));
    entry(&mut out, 278, 4, height);
    entry(&mut out, 279, 4, strip.len() as u32);
    entry(&mut out, 339, 3, 1);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(strip);
    out
}

fn expected_u16(raw: &[u8]) -> VoxelData {
    VoxelData::U16(
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect(),
    )
}

fn read(path: &std::path::Path, channel: usize, width: u32, height: u32) -> VoxelData {
    let image = Image::open(path, 0).expect("the fixture TIFF opens");
    image
        .read_region(0, 0, channel, 0..width, 0..height, 0..1)
        .expect("the fixture region reads")
}

#[test]
fn xz_gray16_reads() {
    ledger();
    let path = dir("xz-gray16").join("xz.tiff");
    std::fs::write(
        &path,
        tiff(
            6,
            4,
            16,
            34925,
            1,
            1,
            include_bytes!("fixtures/tiff-xz-gray16.bin"),
        ),
    )
    .unwrap();
    assert_eq!(
        read(&path, 0, 6, 4),
        expected_u16(include_bytes!("fixtures/tiff-xz-gray16.raw"))
    );
}

#[test]
fn lerc_gray16_reads() {
    ledger();
    let path = dir("lerc-gray16").join("lerc.tiff");
    std::fs::write(
        &path,
        tiff(
            6,
            4,
            16,
            34887,
            1,
            1,
            include_bytes!("fixtures/tiff-lerc-gray16.bin"),
        ),
    )
    .unwrap();
    assert_eq!(
        read(&path, 0, 6, 4),
        expected_u16(include_bytes!("fixtures/tiff-lerc-gray16.raw"))
    );
}

#[test]
fn lerc_rgb16_reads_in_sample_order() {
    ledger();
    let path = dir("lerc-rgb16").join("lerc.tiff");
    std::fs::write(
        &path,
        tiff(
            6,
            4,
            16,
            34887,
            2,
            3,
            include_bytes!("fixtures/tiff-lerc-rgb16.bin"),
        ),
    )
    .unwrap();
    let raw = include_bytes!("fixtures/tiff-lerc-rgb16.raw");
    for channel in 0..3 {
        let expected: Vec<u16> = raw
            .as_chunks::<6>()
            .0
            .iter()
            .map(|pixel| u16::from_le_bytes([pixel[channel * 2], pixel[channel * 2 + 1]]))
            .collect();
        assert_eq!(read(&path, channel, 6, 4), VoxelData::U16(expected));
    }
}

#[test]
fn xz_truncated_stream_fails() {
    ledger();
    let full = include_bytes!("fixtures/tiff-xz-gray16.bin");
    let path = dir("xz-truncated").join("xz.tiff");
    std::fs::write(&path, tiff(6, 4, 16, 34925, 1, 1, &full[..full.len() / 2])).unwrap();
    let failed = match Image::open(&path, 0) {
        Ok(image) => image.read_region(0, 0, 0, 0..6, 0..4, 0..1).is_err(),
        Err(_) => true,
    };
    assert!(failed);
}

#[test]
fn jbig_compression_is_refused_by_name() {
    ledger();
    let path = dir("jbig").join("jbig.tiff");
    std::fs::write(&path, tiff(6, 4, 1, 34661, 1, 1, &[0xff; 8])).unwrap();
    let error = match Image::open(&path, 0) {
        Ok(image) => match image.read_region(0, 0, 0, 0..6, 0..4, 0..1) {
            Ok(_) => panic!("the JBIG strip must not decode"),
            Err(error) => error,
        },
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("JBIG"),
        "the rejection names JBIG: {error}"
    );
}
