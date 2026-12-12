use std::path::{Path, PathBuf};

use grana_format::nd2::{Image, scenes};
use grana_volume::VoxelData;

const CODESTREAM_A: &[u8] = &[
    255, 79, 255, 81, 0, 41, 0, 0, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 15, 1, 1, 255, 82, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1,
    255, 92, 0, 7, 64, 128, 136, 136, 144, 255, 100, 0, 37, 0, 1, 67, 114, 101, 97, 116, 101, 100,
    32, 98, 121, 32, 79, 112, 101, 110, 74, 80, 69, 71, 32, 118, 101, 114, 115, 105, 111, 110, 32,
    50, 46, 53, 46, 52, 255, 144, 0, 10, 0, 0, 0, 0, 0, 31, 0, 1, 255, 147, 207, 252, 48, 32, 8,
    130, 79, 52, 132, 45, 133, 40, 192, 0, 16, 128, 12, 255, 217,
];
const CODESTREAM_B: &[u8] = &[
    255, 79, 255, 81, 0, 41, 0, 0, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0,
    0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 15, 1, 1, 255, 82, 0, 12, 0, 0, 0, 1, 0, 1, 4, 4, 0, 1,
    255, 92, 0, 7, 64, 128, 136, 136, 144, 255, 100, 0, 37, 0, 1, 67, 114, 101, 97, 116, 101, 100,
    32, 98, 121, 32, 79, 112, 101, 110, 74, 80, 69, 71, 32, 118, 101, 114, 115, 105, 111, 110, 32,
    50, 46, 53, 46, 52, 255, 144, 0, 10, 0, 0, 0, 0, 0, 32, 0, 1, 255, 147, 207, 252, 48, 36, 8,
    130, 36, 48, 132, 45, 81, 212, 215, 192, 0, 16, 128, 12, 255, 217,
];

fn chunk(name: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0ABE_CEDAu32.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    let mut name_bytes = name.as_bytes().to_vec();
    name_bytes.resize(32, 0);
    out.extend_from_slice(&name_bytes);
    out.extend_from_slice(payload);
    out
}

fn nd2_file(chunks: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut entries: Vec<(String, u64, u64)> = Vec::new();
    for (name, payload) in chunks {
        entries.push((name.to_string(), out.len() as u64, payload.len() as u64));
        out.extend(chunk(name, payload));
    }
    let map_offset = out.len() as u64;
    let mut map_payload = Vec::new();
    for (name, offset, len) in &entries {
        map_payload.extend_from_slice(name.as_bytes());
        map_payload.extend_from_slice(&offset.to_le_bytes());
        map_payload.extend_from_slice(&len.to_le_bytes());
    }
    map_payload.extend_from_slice(b"ND2 CHUNK MAP SIGNATURE 0000001!");
    map_payload.extend_from_slice(&0u64.to_le_bytes());
    map_payload.extend_from_slice(&0u64.to_le_bytes());
    out.extend(chunk("ND2 FILEMAP SIGNATURE NAME 0001!", &map_payload));
    out.extend_from_slice(&map_offset.to_le_bytes());
    out
}

fn dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-nd2-{name}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn signature_chunk() -> (&'static str, Vec<u8>) {
    let mut payload = b"Ver2.0".to_vec();
    payload.resize(64, 0);
    ("ND2 FILE SIGNATURE CHUNK NAME01!", payload)
}

fn attributes_xml(compression: i64, sequences: u32) -> Vec<u8> {
    format!(
        "<variant version=\"1.0\"><no_name runtype=\"CLxListVariant\">\
         <uiWidth runtype=\"lx_uint32\" value=\"4\"/><uiHeight runtype=\"lx_uint32\" value=\"3\"/>\
         <uiWidthBytes runtype=\"lx_uint32\" value=\"8\"/><uiComp runtype=\"lx_uint32\" value=\"1\"/>\
         <uiBpcInMemory runtype=\"lx_uint32\" value=\"16\"/><uiSequenceCount runtype=\"lx_uint32\" value=\"{sequences}\"/>\
         <eCompression runtype=\"lx_int32\" value=\"{compression}\"/><ePixelType runtype=\"lx_int32\" value=\"1\"/>\
         </no_name></variant>"
    )
    .into_bytes()
}

fn raw_frame(value: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0f64.to_le_bytes());
    for _ in 0..12 {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn read_series(path: &Path, series: usize, time: u32, z: (u32, u32)) -> VoxelData {
    let image = Image::open(path, series).expect("the fixture ND2 opens");
    image
        .read_region(time, 0, 0, 0..4, 0..3, z.0..z.1)
        .expect("the fixture region reads")
}

#[test]
fn xy_loop_positions_map_through_valid_mask() {
    let dir = dir("xy");
    let points = (0..3)
        .map(|index| {
            format!(
                "<no_name runtype=\"CLxListVariant\"><dPosName runtype=\"CLxStringW\" value=\"P{index}\"/><dPosX runtype=\"double\" value=\"0\"/></no_name>"
            )
        })
        .collect::<String>();
    let metadata = format!(
        "<variant version=\"1.0\"><no_name runtype=\"CLxListVariant\">\
         <eType runtype=\"lx_int32\" value=\"1\"/>\
         <uLoopPars runtype=\"CLxListVariant\"><uiCount runtype=\"lx_uint32\" value=\"2\"/><dPeriod runtype=\"double\" value=\"1000\"/></uLoopPars>\
         <ppNextLevelEx runtype=\"CLxListVariant\"><no_name runtype=\"CLxListVariant\">\
         <eType runtype=\"lx_int32\" value=\"2\"/>\
         <uLoopPars runtype=\"CLxListVariant\"><uiCount runtype=\"lx_uint32\" value=\"3\"/><Points>{points}</Points></uLoopPars>\
         <pItemValid runtype=\"CLxByteArray\" value=\"AQAB\"/>\
         <ppNextLevelEx runtype=\"CLxListVariant\"><no_name runtype=\"CLxListVariant\">\
         <eType runtype=\"lx_int32\" value=\"4\"/>\
         <uLoopPars runtype=\"CLxListVariant\"><uiCount runtype=\"lx_uint32\" value=\"2\"/><dZStep runtype=\"double\" value=\"1.5\"/></uLoopPars>\
         </no_name></ppNextLevelEx></no_name></ppNextLevelEx></no_name></variant>"
    )
    .into_bytes();
    let mut chunks: Vec<(&str, Vec<u8>)> = vec![
        signature_chunk(),
        ("ImageAttributes!", attributes_xml(2, 8)),
        ("ImageMetadata!", metadata),
    ];
    let owned: Vec<(String, Vec<u8>)> = (0..8)
        .map(|frame| (format!("ImageDataSeq|{frame}!"), raw_frame(1000 + frame)))
        .collect();
    for (name, payload) in &owned {
        chunks.push((name.as_str(), payload.clone()));
    }
    let path = dir.join("xy.nd2");
    std::fs::write(&path, nd2_file(&chunks)).unwrap();
    let found = scenes(&path).expect("the XY file opens");
    assert_eq!(found.len(), 2, "only the two valid positions become scenes");
    assert_eq!(found[0].name(), Some("P0"));
    assert_eq!(found[1].name(), Some("P2"));
    let expected0 = VoxelData::U16(vec![1005; 12]);
    let expected1 = VoxelData::U16(vec![1007; 12]);
    assert_eq!(read_series(&path, 0, 1, (1, 2)), expected0);
    assert_eq!(read_series(&path, 1, 1, (1, 2)), expected1);
}

fn ledger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

#[test]
fn lossy_frames_fail_with_explicit_unsupported() {
    ledger();
    let dir = dir("lossy");
    let mut frame = Vec::new();
    frame.extend_from_slice(&0f64.to_le_bytes());
    frame.extend_from_slice(CODESTREAM_A);
    let chunks: Vec<(&str, Vec<u8>)> = vec![
        signature_chunk(),
        ("ImageAttributes!", attributes_xml(1, 1)),
        ("ImageDataSeq|0!", frame),
    ];
    let path = dir.join("lossy.nd2");
    std::fs::write(&path, nd2_file(&chunks)).unwrap();
    assert_eq!(scenes(&path).expect("the metadata reads").len(), 1);
    let error = match Image::open(&path, 0) {
        Ok(_) => panic!("lossy frames open"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        grana_format::nd2::Error::Unsupported { .. }
    ));
    assert!(error.to_string().contains("eCompression 1"));
}

fn jp2_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn legacy_file(with_map: bool) -> Vec<u8> {
    let mut out = vec![
        0, 0, 0, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ];
    let mut entries: Vec<([u8; 4], [u8; 4], u64)> = vec![(*b"jP  ", *b"LUNK", 0)];
    let mut push = |out: &mut Vec<u8>, kind: &[u8; 4], tag: &[u8; 4], payload: &[u8]| {
        entries.push((*kind, *tag, out.len() as u64));
        out.extend(jp2_box(kind, payload));
    };
    push(&mut out, b"ftyp", b"LUNK", b"jp2 \x00\x00\x00\x00jp2 ");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&3u32.to_be_bytes());
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&1u16.to_be_bytes());
    ihdr.extend_from_slice(&[15, 7, 0, 0]);
    push(&mut out, b"jp2h", b"LUNK", &jp2_box(b"ihdr", &ihdr));
    push(&mut out, b"jp2c", b"LUNK", CODESTREAM_A);
    push(&mut out, b"jp2c", b"LUNK", CODESTREAM_B);
    push(
        &mut out,
        b"xml ",
        b"ARTT",
        b"<AdvancedImageAttributes SignificantBits=\"16\" VirtualComponents=\"1\"/>",
    );
    push(
        &mut out,
        b"xml ",
        b"ACAL",
        b"<Calibration Calibration_11=\"0.16\" Calibration_22=\"0.16\"/>",
    );
    for _ in 0..2 {
        push(
            &mut out,
            b"xml ",
            b"VCAL",
            b"<CalibrationSeq><variant version=\"1.0\"><no_name runtype=\"CLxListVariant\"><dCalibration runtype=\"double\" value=\"0.16\"/><dAspect runtype=\"double\" value=\"1\"/><sObjective runtype=\"CLxStringW\" value=\"CFI\"/></no_name></variant></CalibrationSeq>",
        );
    }
    for _ in 0..2 {
        push(
            &mut out,
            b"xml ",
            b"VIMD",
            b"<MetadataSeq><variant version=\"1.0\"><no_name runtype=\"CLxListVariant\"><dTimeMSec runtype=\"double\" value=\"0\"/><sPicturePlanes runtype=\"CLxListVariant\"><sPlaneNew runtype=\"CLxListVariant\"><a0 runtype=\"CLxListVariant\"><sDescription runtype=\"CLxStringW\" value=\"DAPI\"/><uiCompCount runtype=\"lx_uint32\" value=\"1\"/><uiColor runtype=\"lx_uint32\" value=\"255\"/></a0></sPlaneNew></sPicturePlanes></no_name></variant></MetadataSeq>",
        );
    }
    push(
        &mut out,
        b"xml ",
        b"AIMD",
        b"<Metadata><variant version=\"1.0\"><no_name runtype=\"CLxListVariant\"><eType runtype=\"lx_int32\" value=\"1\"/><uLoopPars runtype=\"CLxListVariant\"><uiCount runtype=\"lx_uint32\" value=\"2\"/><dPeriod runtype=\"double\" value=\"1000\"/></uLoopPars></no_name></variant></Metadata>",
    );
    if with_map {
        let map_start = out.len() as u64;
        out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for (kind, tag, offset) in &entries {
            out.extend_from_slice(kind);
            out.extend_from_slice(tag);
            out.extend_from_slice(&offset.to_le_bytes());
        }
        out.extend_from_slice(b"LABORATORY IMAGING ND BOX MAP 00");
        let distance = out.len() as u64 + 8 - map_start;
        out.extend_from_slice(&distance.to_le_bytes());
    }
    out
}

#[test]
fn attributes_without_kind_or_compression_default_to_unsigned_raw() {
    let dir = dir("old-attrs");
    let attributes = "<variant version=\"1.0\"><no_name runtype=\"CLxListVariant\">\
         <uiWidth runtype=\"lx_uint32\" value=\"4\"/><uiHeight runtype=\"lx_uint32\" value=\"3\"/>\
         <uiWidthBytes runtype=\"lx_uint32\" value=\"8\"/><uiComp runtype=\"lx_uint32\" value=\"1\"/>\
         <uiBpcInMemory runtype=\"lx_uint32\" value=\"16\"/><uiBpcSignificant runtype=\"lx_uint32\" value=\"14\"/>\
         <uiSequenceCount runtype=\"lx_uint32\" value=\"1\"/>\
         </no_name></variant>"
        .as_bytes()
        .to_vec();
    let chunks: Vec<(&str, Vec<u8>)> = vec![
        signature_chunk(),
        ("ImageAttributes!", attributes),
        ("ImageDataSeq|0!", raw_frame(1000)),
    ];
    let path = dir.join("old.nd2");
    std::fs::write(&path, nd2_file(&chunks)).unwrap();
    assert_eq!(
        read_series(&path, 0, 0, (0, 1)),
        VoxelData::U16(vec![1000; 12])
    );
}

#[test]
fn msvc_float_literals_in_metadata_do_not_break_open() {
    let dir = dir("msvc-float");
    let sequence = "<variant version=\"1.0\"><no_name runtype=\"CLxListVariant\">\
         <dCalibration runtype=\"double\" value=\"-1.#INF00000000000\"/>\
         <dTimeMSec runtype=\"double\" value=\"1.#IND00000000000\"/>\
         </no_name></variant>"
        .as_bytes()
        .to_vec();
    let chunks: Vec<(&str, Vec<u8>)> = vec![
        signature_chunk(),
        ("ImageAttributes!", attributes_xml(2, 1)),
        ("ImageMetadataSeq|0!", sequence),
        ("ImageDataSeq|0!", raw_frame(1000)),
    ];
    let path = dir.join("msvc.nd2");
    std::fs::write(&path, nd2_file(&chunks)).unwrap();
    assert_eq!(
        read_series(&path, 0, 0, (0, 1)),
        VoxelData::U16(vec![1000; 12])
    );
}

#[test]
fn legacy_detection_uses_box_map_tail_or_nd2_extension() {
    let dir = dir("detect");
    let mapped = dir.join("mapped.jp2");
    std::fs::write(&mapped, legacy_file(true)).unwrap();
    assert!(grana_format::nd2::is_nd2(&mapped));
    let walked = dir.join("walked.nd2");
    std::fs::write(&walked, legacy_file(false)).unwrap();
    assert!(grana_format::nd2::is_nd2(&walked));
    let plain = dir.join("plain.jp2");
    std::fs::write(&plain, &legacy_file(false)[..32]).unwrap();
    assert!(!grana_format::nd2::is_nd2(&plain));
    let modern = dir.join("modern.bin");
    std::fs::write(
        &modern,
        nd2_file(&[
            signature_chunk(),
            ("ImageAttributes!", attributes_xml(2, 1)),
        ]),
    )
    .unwrap();
    assert!(grana_format::nd2::is_nd2(&modern));
}

#[test]
fn truncated_uncompressed_frame_is_rejected() {
    ledger();
    let dir = dir("truncated");
    let mut frame = Vec::new();
    frame.extend_from_slice(&0f64.to_le_bytes());
    for index in 0..10u16 {
        frame.extend_from_slice(&(1000 + index).to_le_bytes());
    }
    let chunks: Vec<(&str, Vec<u8>)> = vec![
        signature_chunk(),
        ("ImageAttributes!", attributes_xml(2, 1)),
        ("ImageDataSeq|0!", frame),
    ];
    let path = dir.join("truncated.nd2");
    std::fs::write(&path, nd2_file(&chunks)).unwrap();
    let error = match Image::open(&path, 0) {
        Ok(_) => panic!("a truncated uncompressed frame opens"),
        Err(error) => error,
    };
    let detail = error.to_string();
    assert!(
        detail.contains("holds") && detail.contains("geometry needs"),
        "the truncation error names the frame shortage: {detail}"
    );
}

#[test]
fn legacy_jp2_frames_decode() {
    let dir = dir("legacy");
    for with_map in [true, false] {
        let path = dir.join(if with_map {
            "legacy.nd2"
        } else {
            "legacy-walk.nd2"
        });
        std::fs::write(&path, legacy_file(with_map)).unwrap();
        let first: Vec<u16> = (0..12).map(|index| 1000 + index).collect();
        let second: Vec<u16> = (0..12).map(|index| 2000 + index).collect();
        assert_eq!(read_series(&path, 0, 0, (0, 1)), VoxelData::U16(first));
        assert_eq!(read_series(&path, 0, 1, (0, 1)), VoxelData::U16(second));
    }
}
