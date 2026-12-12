use std::path::PathBuf;

use grana_format::tiff::Image;
use grana_volume::VoxelData;

const CODESTREAM: &[u8] = &[
    255, 79, 255, 81, 0, 41, 0, 0, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 15, 1, 1, 255, 82, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1,
    255, 92, 0, 7, 64, 128, 136, 136, 144, 255, 100, 0, 37, 0, 1, 67, 114, 101, 97, 116, 101, 100,
    32, 98, 121, 32, 79, 112, 101, 110, 74, 80, 69, 71, 32, 118, 101, 114, 115, 105, 111, 110, 32,
    50, 46, 53, 46, 52, 255, 144, 0, 10, 0, 0, 0, 0, 0, 31, 0, 1, 255, 147, 207, 252, 48, 32, 8,
    130, 79, 52, 132, 45, 133, 40, 192, 0, 16, 128, 12, 255, 217,
];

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

fn tiff(width: u32, height: u32, bits: u16, compression: u16, strip: &[u8]) -> Vec<u8> {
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
    entry(&mut out, 262, 3, 1);
    entry(&mut out, 273, 4, strip_offset);
    entry(&mut out, 277, 3, 1);
    entry(&mut out, 278, 4, height);
    entry(&mut out, 279, 4, strip.len() as u32);
    entry(&mut out, 339, 3, 1);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(strip);
    out
}

fn jp2_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn jp2_container() -> Vec<u8> {
    let mut out = vec![
        0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ];
    out.extend(jp2_box(b"ftyp", b"jp2 \x00\x00\x00\x00jp2 "));
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&3u32.to_be_bytes());
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&1u16.to_be_bytes());
    ihdr.extend_from_slice(&[15, 7, 0, 0]);
    out.extend(jp2_box(b"jp2h", &jp2_box(b"ihdr", &ihdr)));
    out.extend(jp2_box(b"jp2c", CODESTREAM));
    out
}

fn read(path: &std::path::Path, width: u32, height: u32) -> VoxelData {
    let image = Image::open(path, 0).expect("the fixture TIFF opens");
    image
        .read_region(0, 0, 0, 0..width, 0..height, 0..1)
        .expect("the fixture region reads")
}

#[test]
fn jpeg2000_raw_codestream_reads() {
    ledger();
    let path = dir("jp2-raw").join("raw.tiff");
    std::fs::write(&path, tiff(4, 3, 16, 34713, CODESTREAM)).unwrap();
    let expected: Vec<u16> = (0..12).map(|index| 1000 + index).collect();
    assert_eq!(read(&path, 4, 3), VoxelData::U16(expected));
}

#[test]
fn jpeg2000_container_reads() {
    ledger();
    let path = dir("jp2-box").join("boxed.tiff");
    std::fs::write(&path, tiff(4, 3, 16, 34712, &jp2_container())).unwrap();
    let expected: Vec<u16> = (0..12).map(|index| 1000 + index).collect();
    assert_eq!(read(&path, 4, 3), VoxelData::U16(expected));
}

fn push_bits(bits: &mut Vec<u8>, value: u32, length: u32) {
    for shift in (0..length).rev() {
        bits.push(((value >> shift) & 1) as u8);
    }
}

#[test]
fn fax3_group3_reads() {
    ledger();
    let mut bits = Vec::new();
    push_bits(&mut bits, 1, 12);
    push_bits(&mut bits, 0b10011, 5);
    push_bits(&mut bits, 0b000101, 6);
    push_bits(&mut bits, 1, 12);
    while !bits.len().is_multiple_of(8) {
        bits.push(0);
    }
    let strip: Vec<u8> = bits
        .as_chunks::<8>()
        .0
        .iter()
        .map(|byte| byte.iter().fold(0u8, |held, bit| (held << 1) | bit))
        .collect();
    let path = dir("fax3").join("fax3.tiff");
    std::fs::write(&path, tiff(16, 1, 1, 3, &strip)).unwrap();
    let mut expected = vec![0u8; 8];
    expected.extend_from_slice(&[1u8; 8]);
    assert_eq!(read(&path, 16, 1), VoxelData::U8(expected));
}

#[test]
fn fax4_group4_reads() {
    ledger();
    let line: Vec<fax::Color> = std::iter::repeat_n(fax::Color::White, 8)
        .chain(std::iter::repeat_n(fax::Color::Black, 8))
        .collect();
    let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
    encoder
        .encode_line(line.iter().copied(), 16)
        .expect("the first line encodes");
    encoder
        .encode_line(line.iter().copied(), 16)
        .expect("the second line encodes");
    let strip = encoder.finish().expect("the fax stream finishes").finish();
    let path = dir("fax4").join("fax4.tiff");
    std::fs::write(&path, tiff(16, 2, 1, 4, &strip)).unwrap();
    let mut expected = vec![0u8; 8];
    expected.extend_from_slice(&[1u8; 8]);
    expected.extend_from_slice(&expected.clone());
    assert_eq!(read(&path, 16, 2), VoxelData::U8(expected));
}
