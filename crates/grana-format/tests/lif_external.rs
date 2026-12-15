use std::path::{Path, PathBuf};

use grana_format::lif::{Image, scenes};
use grana_volume::VoxelData;

fn dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("grana-lif-{name}"));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("the fixture directory is created");
    path
}

fn text_block(xml: &str) -> Vec<u8> {
    let units = xml.encode_utf16().collect::<Vec<u16>>();
    let mut out = Vec::new();
    out.extend_from_slice(&0x70u32.to_le_bytes());
    out.extend_from_slice(&((2 * units.len() + 5) as u32).to_le_bytes());
    out.push(0x2A);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn memory_block(id: &str, payload: &[u8]) -> Vec<u8> {
    let units = id.encode_utf16().collect::<Vec<u16>>();
    let mut out = Vec::new();
    out.extend_from_slice(&0x70u32.to_le_bytes());
    out.extend_from_slice(&((2 * units.len() + 14) as u32).to_le_bytes());
    out.push(0x2A);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.push(0x2A);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn lif_file(xml: &str, blocks: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = text_block(xml);
    for (id, payload) in blocks {
        out.extend(memory_block(id, payload));
    }
    out
}

fn lof_file(payload: &[u8], xml_fragment: &str) -> Vec<u8> {
    let mut out = text_block("LMS_Object_File");
    out.push(0x2A);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.push(0x2A);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(0x2A);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(payload);
    out.extend(text_block(xml_fragment));
    out
}

fn tiff_header(entries: &[(u16, u16, u32, u32)], pixels_at: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    let _ = pixels_at;
    out
}

fn tiff_gray16(width: u32, height: u32, pixels: &[u16]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let data_offset = 8 + 2 + 9 * 12 + 4;
    let mut out = tiff_header(
        &[
            (256, 4, 1, width),
            (257, 4, 1, height),
            (258, 3, 1, 16),
            (259, 3, 1, 1),
            (262, 3, 1, 1),
            (273, 4, 1, data_offset),
            (277, 3, 1, 1),
            (278, 4, 1, height),
            (279, 4, 1, (pixels.len() * 2) as u32),
        ],
        data_offset,
    );
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

fn tiff_rgb16(width: u32, height: u32, pixels: &[(u16, u16, u16)]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let bits_offset = 8 + 2 + 10 * 12 + 4;
    let data_offset = bits_offset + 6;
    let mut out = tiff_header(
        &[
            (256, 4, 1, width),
            (257, 4, 1, height),
            (258, 3, 3, bits_offset),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, data_offset),
            (277, 3, 1, 3),
            (278, 4, 1, height),
            (279, 4, 1, (pixels.len() * 6) as u32),
            (284, 3, 1, 1),
        ],
        data_offset,
    );
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    for (r, g, b) in pixels {
        out.extend_from_slice(&r.to_le_bytes());
        out.extend_from_slice(&g.to_le_bytes());
        out.extend_from_slice(&b.to_le_bytes());
    }
    out
}

fn bmp_gray24(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let row_stride = (width as usize * 24).div_ceil(32) * 4;
    let data_len = row_stride * height as usize;
    let mut out = Vec::new();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for row in (0..height).rev() {
        for column in 0..width {
            let value = pixels[(row * width + column) as usize];
            out.extend_from_slice(&[value, value, value]);
        }
        out.resize(out.len() + (row_stride - width as usize * 3), 0);
    }
    out
}

fn png_gray8(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("the PNG header is written");
        writer
            .write_image_data(pixels)
            .expect("the PNG pixels are written");
    }
    out
}

#[derive(Clone, Copy)]
struct ChannelSpec {
    inc: u64,
    tag: u32,
    data_type: u32,
    resolution: u32,
}

fn image_xml(channels: &[ChannelSpec], z: u32, t: u32, bps: u64, rotation: u32) -> String {
    let channel_xml = channels
        .iter()
        .map(|channel| {
            format!(
                "<ChannelDescription DataType=\"{}\" ChannelTag=\"{}\" Resolution=\"{}\" BytesInc=\"{}\"/>",
                channel.data_type, channel.tag, channel.resolution, channel.inc
            )
        })
        .collect::<String>();
    let plane = 12 * bps;
    let t_inc = plane * u64::from(z) * channels.len() as u64;
    let rotation_xml = if rotation > 1 {
        format!(
            "<DimensionDescription DimID=\"6\" NumberOfElements=\"{rotation}\" Origin=\"0\" Length=\"0\" Unit=\"\" BytesInc=\"{}\"/>",
            t_inc * u64::from(t)
        )
    } else {
        String::new()
    };
    format!(
        "<Image><ImageDescription><Channels>{channel_xml}</Channels><Dimensions>\
         <DimensionDescription DimID=\"1\" NumberOfElements=\"4\" Origin=\"0\" Length=\"0.000003\" Unit=\"m\" BytesInc=\"{bps}\"/>\
         <DimensionDescription DimID=\"2\" NumberOfElements=\"3\" Origin=\"0\" Length=\"0.000002\" Unit=\"m\" BytesInc=\"{}\"/>\
         <DimensionDescription DimID=\"3\" NumberOfElements=\"{z}\" Origin=\"0\" Length=\"0.000001\" Unit=\"m\" BytesInc=\"{plane}\"/>\
         <DimensionDescription DimID=\"4\" NumberOfElements=\"{t}\" Origin=\"0\" Length=\"0\" Unit=\"m\" BytesInc=\"{t_inc}\"/>\
         {rotation_xml}</Dimensions></ImageDescription></Image>",
        4 * bps
    )
}

fn plane_values(base: u16, count: usize) -> Vec<u16> {
    (0..count).map(|index| base + index as u16).collect()
}

fn payload_u16(values: &[u16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn read_all(path: &Path, channel: usize, z: u32) -> VoxelData {
    read_series(path, 0, channel, z)
}

fn read_series(path: &Path, series: usize, channel: usize, z: u32) -> VoxelData {
    let image = Image::open(path, series).expect("the fixture image opens");
    image
        .read_region(0, 0, channel, 0..4, 0..3, 0..z)
        .expect("the fixture region reads")
}

fn write_inline(dir: &Path, image: &str, payload: &[u8]) -> PathBuf {
    let xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory MemoryBlockID=\"MemBlock_0\"/></Element></LMSDataContainerHeader>"
    );
    let path = dir.join("inline.lif");
    std::fs::write(&path, lif_file(&xml, &[("MemBlock_0", payload)])).unwrap();
    path
}

const JPEG_P0: &[u8] = &[
    255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219, 0, 67, 0, 2,
    1, 1, 1, 1, 1, 2, 1, 1, 1, 2, 2, 2, 2, 2, 4, 3, 2, 2, 2, 2, 5, 4, 4, 3, 4, 6, 5, 6, 6, 6, 5, 6,
    6, 6, 7, 9, 8, 6, 7, 9, 7, 6, 6, 8, 11, 8, 9, 10, 10, 10, 10, 10, 6, 8, 11, 12, 11, 10, 12, 9,
    10, 10, 10, 255, 192, 0, 11, 8, 0, 3, 0, 4, 1, 1, 17, 0, 255, 196, 0, 31, 0, 0, 1, 5, 1, 1, 1,
    1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 16,
    0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125, 1, 2, 3, 0, 4, 17, 5, 18, 33, 49, 65, 6, 19,
    81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66, 177, 193, 21, 82, 209, 240, 36, 51, 98,
    114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39, 40, 41, 42, 52, 53, 54, 55, 56, 57, 58, 67,
    68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105,
    106, 115, 116, 117, 118, 119, 120, 121, 122, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147,
    148, 149, 150, 151, 152, 153, 154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180,
    181, 182, 183, 184, 185, 186, 194, 195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213,
    214, 215, 216, 217, 218, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 241, 242, 243, 244,
    245, 246, 247, 248, 249, 250, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0, 243, 75, 11, 59, 95, 179, 47,
    238, 86, 191, 255, 217,
];
const JPEG_P1: &[u8] = &[
    255, 216, 255, 224, 0, 16, 74, 70, 73, 70, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 255, 219, 0, 67, 0, 2,
    1, 1, 1, 1, 1, 2, 1, 1, 1, 2, 2, 2, 2, 2, 4, 3, 2, 2, 2, 2, 5, 4, 4, 3, 4, 6, 5, 6, 6, 6, 5, 6,
    6, 6, 7, 9, 8, 6, 7, 9, 7, 6, 6, 8, 11, 8, 9, 10, 10, 10, 10, 10, 6, 8, 11, 12, 11, 10, 12, 9,
    10, 10, 10, 255, 192, 0, 11, 8, 0, 3, 0, 4, 1, 1, 17, 0, 255, 196, 0, 31, 0, 0, 1, 5, 1, 1, 1,
    1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 255, 196, 0, 181, 16,
    0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125, 1, 2, 3, 0, 4, 17, 5, 18, 33, 49, 65, 6, 19,
    81, 97, 7, 34, 113, 20, 50, 129, 145, 161, 8, 35, 66, 177, 193, 21, 82, 209, 240, 36, 51, 98,
    114, 130, 9, 10, 22, 23, 24, 25, 26, 37, 38, 39, 40, 41, 42, 52, 53, 54, 55, 56, 57, 58, 67,
    68, 69, 70, 71, 72, 73, 74, 83, 84, 85, 86, 87, 88, 89, 90, 99, 100, 101, 102, 103, 104, 105,
    106, 115, 116, 117, 118, 119, 120, 121, 122, 131, 132, 133, 134, 135, 136, 137, 138, 146, 147,
    148, 149, 150, 151, 152, 153, 154, 162, 163, 164, 165, 166, 167, 168, 169, 170, 178, 179, 180,
    181, 182, 183, 184, 185, 186, 194, 195, 196, 197, 198, 199, 200, 201, 202, 210, 211, 212, 213,
    214, 215, 216, 217, 218, 225, 226, 227, 228, 229, 230, 231, 232, 233, 234, 241, 242, 243, 244,
    245, 246, 247, 248, 249, 250, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0, 247, 235, 11, 59, 95, 179, 47,
    238, 86, 191, 255, 217,
];

fn ledger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

#[test]
fn xlif_lof_matches_inline_lif() {
    let dir = dir("xlif-lof");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let values = plane_values(1000, 24);
    let payload = payload_u16(&values);
    let inline = write_inline(&dir, &image, &payload);
    let lof = dir.join("img.lof");
    std::fs::write(&lof, lof_file(&payload, &format!("<Data>{image}</Data>"))).unwrap();
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"{}\" MemoryBlockID=\"MemBlock_0\"><Block File=\"img.lof\" Offset=\"0\" Size=\"{}\"/></Memory></Element></LMSDataContainerHeader>",
        payload.len(),
        payload.len()
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_all(&xlif, 0, 2), read_all(&inline, 0, 2));
    assert_eq!(read_all(&xlif, 0, 2), VoxelData::U16(values));
}

#[test]
fn xlif_tiff_frames_match_inline_lif() {
    ledger();
    let dir = dir("xlif-tiff");
    let image = image_xml(
        &[
            ChannelSpec {
                inc: 0,
                tag: 0,
                data_type: 0,
                resolution: 16,
            },
            ChannelSpec {
                inc: 48,
                tag: 0,
                data_type: 0,
                resolution: 16,
            },
        ],
        2,
        1,
        2,
        1,
    );
    let mut values = Vec::new();
    for plane in 0..4u16 {
        values.extend(plane_values(2000 + plane * 100, 12));
    }
    let payload = payload_u16(&values);
    let inline = write_inline(&dir, &image, &payload);
    let mut refs = String::new();
    for plane in 0..4usize {
        let name = if plane == 2 {
            "frame 2.tif".to_string()
        } else {
            format!("frame{plane}.tif")
        };
        let listed = name.replace(' ', "%20");
        let pixels = &values[plane * 12..(plane + 1) * 12];
        std::fs::write(dir.join(&name), tiff_gray16(4, 3, pixels)).unwrap();
        refs.push_str(&format!(
            "<Frame File=\"{listed}\" Offset=\"{}\" Size=\"24\"/>",
            plane * 24
        ));
    }
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"96\" MemoryBlockID=\"MemBlock_0\">{refs}</Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_all(&xlif, 0, 2), read_all(&inline, 0, 2));
    assert_eq!(read_all(&xlif, 1, 2), read_all(&inline, 1, 2));
    assert_eq!(read_all(&xlif, 1, 2), VoxelData::U16(values[24..].to_vec()));
}

#[test]
fn xlif_png_and_bmp_frames_match_inline_lif() {
    let dir = dir("xlif-still");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 8,
        }],
        2,
        1,
        1,
        1,
    );
    let mut values = Vec::new();
    for base in [60u8, 140] {
        values.extend((0..12u8).map(|index| base + index));
    }
    let inline = write_inline(&dir, &image, &values);
    std::fs::write(dir.join("p0.png"), png_gray8(4, 3, &values[0..12])).unwrap();
    std::fs::write(dir.join("p1.png"), png_gray8(4, 3, &values[12..24])).unwrap();
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"24\" MemoryBlockID=\"MemBlock_0\"><Frame File=\"p0.png\" Offset=\"0\" Size=\"12\"/><Frame File=\"p1.png\" Offset=\"12\" Size=\"12\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_all(&xlif, 0, 2), read_all(&inline, 0, 2));
    assert_eq!(read_all(&xlif, 0, 2), VoxelData::U8(values.clone()));

    let bmp_xlif = dir.join("bmp.xlif");
    std::fs::write(dir.join("b0.bmp"), bmp_gray24(4, 3, &values[0..12])).unwrap();
    std::fs::write(dir.join("b1.bmp"), bmp_gray24(4, 3, &values[12..24])).unwrap();
    let bmp_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"24\" MemoryBlockID=\"MemBlock_0\"><Frame File=\"b0.bmp\" Offset=\"0\" Size=\"12\"/><Frame File=\"b1.bmp\" Offset=\"12\" Size=\"12\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&bmp_xlif, bmp_xml).unwrap();
    assert_eq!(read_all(&bmp_xlif, 0, 2), read_all(&inline, 0, 2));
}

#[test]
fn xlif_jpeg_frames_decode() {
    let dir = dir("xlif-jpeg");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 8,
        }],
        2,
        1,
        1,
        1,
    );
    let mut values = Vec::new();
    for base in [100u8, 150] {
        for index in 0..12u8 {
            values.push(base + (index % 4) * 2 + (index / 4) * 3);
        }
    }
    std::fs::write(dir.join("j0.jpg"), JPEG_P0).unwrap();
    std::fs::write(dir.join("j1.jpg"), JPEG_P1).unwrap();
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"24\" MemoryBlockID=\"MemBlock_0\"><Frame File=\"j0.jpg\" Offset=\"0\" Size=\"12\"/><Frame File=\"j1.jpg\" Offset=\"12\" Size=\"12\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    let VoxelData::U8(got) = read_all(&xlif, 0, 2) else {
        panic!("the JPEG frames decode to bytes");
    };
    assert_eq!(got.len(), values.len());
    let worst = got
        .iter()
        .zip(&values)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .expect("samples exist");
    assert!(
        worst <= 32,
        "JPEG samples stay within {worst} of the source"
    );
    let mean = |plane: usize| -> f32 {
        got[plane * 12..(plane + 1) * 12]
            .iter()
            .zip(&values[plane * 12..(plane + 1) * 12])
            .map(|(a, b)| f32::from(a.abs_diff(*b)))
            .sum::<f32>()
            / 12.0
    };
    assert!(
        mean(0) < 25.0 && mean(1) < 25.0,
        "each JPEG frame decodes to its own plane (means {} and {})",
        mean(0),
        mean(1)
    );
}

#[test]
fn xlif_rgb_tiff_remaps_by_channel_tag() {
    ledger();
    let dir = dir("xlif-rgb");
    let image = image_xml(
        &[
            ChannelSpec {
                inc: 0,
                tag: 3,
                data_type: 0,
                resolution: 16,
            },
            ChannelSpec {
                inc: 24,
                tag: 2,
                data_type: 0,
                resolution: 16,
            },
            ChannelSpec {
                inc: 48,
                tag: 1,
                data_type: 0,
                resolution: 16,
            },
        ],
        1,
        1,
        2,
        1,
    );
    let blue = plane_values(100, 12);
    let green = plane_values(500, 12);
    let red = plane_values(900, 12);
    let mut payload = Vec::new();
    payload.extend(payload_u16(&blue));
    payload.extend(payload_u16(&green));
    payload.extend(payload_u16(&red));
    let inline = write_inline(&dir, &image, &payload);
    let pixels: Vec<(u16, u16, u16)> = (0..12)
        .map(|index| (red[index], green[index], blue[index]))
        .collect();
    std::fs::write(dir.join("rgb.tif"), tiff_rgb16(4, 3, &pixels)).unwrap();
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"72\" MemoryBlockID=\"MemBlock_0\"><Frame File=\"rgb.tif\" Offset=\"0\" Size=\"72\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_all(&xlif, 0, 1), read_all(&inline, 0, 1));
    assert_eq!(read_all(&xlif, 1, 1), read_all(&inline, 1, 1));
    assert_eq!(read_all(&xlif, 2, 1), read_all(&inline, 2, 1));
    assert_eq!(read_all(&xlif, 0, 1), VoxelData::U16(blue));
    assert_eq!(read_all(&xlif, 2, 1), VoxelData::U16(red));
}

#[test]
fn xlif_half_tiff_matches_inline_lif() {
    ledger();
    let dir = dir("xlif-half");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 1,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let patterns: Vec<u16> = (0..24).map(|index| 0x3800 + index * 0x0100).collect();
    let payload = payload_u16(&patterns);
    let inline = write_inline(&dir, &image, &payload);
    std::fs::write(dir.join("h0.tif"), tiff_gray16(4, 3, &patterns[0..12])).unwrap();
    std::fs::write(dir.join("h1.tif"), tiff_gray16(4, 3, &patterns[12..24])).unwrap();
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"48\" MemoryBlockID=\"MemBlock_0\"><Frame File=\"h0.tif\" Offset=\"0\" Size=\"24\"/><Frame File=\"h1.tif\" Offset=\"24\" Size=\"24\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_all(&xlif, 0, 2), read_all(&inline, 0, 2));
}

#[test]
fn xlif_split_tiff_matches_inline_lif() {
    ledger();
    let dir = dir("xlif-split");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        2,
    );
    let mut values = Vec::new();
    for base in [1000u16, 1100, 5000, 5100] {
        values.extend(plane_values(base, 12));
    }
    let payload = payload_u16(&values);
    let inline = write_inline(&dir, &image, &payload);
    let mut refs = String::new();
    for plane in 0..4usize {
        let name = format!("s{plane}.tif");
        std::fs::write(
            dir.join(&name),
            tiff_gray16(4, 3, &values[plane * 12..(plane + 1) * 12]),
        )
        .unwrap();
        refs.push_str(&format!(
            "<Frame File=\"{name}\" Offset=\"{}\" Size=\"24\"/>",
            plane * 24
        ));
    }
    let xlif = dir.join("img.xlif");
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"96\" MemoryBlockID=\"MemBlock_0\">{refs}</Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert_eq!(read_series(&xlif, 0, 0, 2), read_series(&inline, 0, 0, 2));
    assert_eq!(read_series(&xlif, 1, 0, 2), read_series(&inline, 1, 0, 2));
    assert_eq!(
        read_series(&xlif, 1, 0, 2),
        VoxelData::U16(values[24..].to_vec())
    );
}

#[test]
fn xlef_collection_follows_xlif_and_xlcf() {
    let dir = dir("xlef");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let values = plane_values(3000, 24);
    let payload = payload_u16(&values);
    std::fs::write(
        dir.join("img.lof"),
        lof_file(&payload, &format!("<Data>{image}</Data>")),
    )
    .unwrap();
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"48\" MemoryBlockID=\"MemBlock_0\"><Block File=\"../img.lof\" Offset=\"0\" Size=\"48\"/></Memory></Element></LMSDataContainerHeader>"
    );
    std::fs::write(dir.join("sub/img.xlif"), xlif_xml).unwrap();
    let xlcf = "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Group\"><Children><Reference File=\"img.xlif\"/></Children></Element></LMSDataContainerHeader>";
    std::fs::write(dir.join("sub/group.xlcf"), xlcf).unwrap();
    let xlef = "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Project\"><Children><Reference File=\"sub/group.xlcf\"/></Children></Element></LMSDataContainerHeader>";
    let xlef_path = dir.join("project.xlef");
    std::fs::write(&xlef_path, xlef).unwrap();
    let found = scenes(&xlef_path).expect("the collection opens");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name(), Some("Group/Exp"));
    assert_eq!(read_all(&xlef_path, 0, 2), VoxelData::U16(values));
}

#[test]
fn mixed_channel_formats_are_rejected() {
    let dir = dir("mixed-formats");
    let image = image_xml(
        &[
            ChannelSpec {
                inc: 0,
                tag: 0,
                data_type: 0,
                resolution: 16,
            },
            ChannelSpec {
                inc: 48,
                tag: 0,
                data_type: 0,
                resolution: 8,
            },
        ],
        2,
        1,
        2,
        1,
    );
    let payload = vec![0u8; 96];
    let inline = write_inline(&dir, &image, &payload);
    assert!(
        scenes(&inline).is_err(),
        "channels in different sample formats are rejected"
    );
}

#[test]
fn channels_without_required_attributes_are_rejected() {
    let dir = dir("absent-attrs");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let payload = vec![0u8; 48];
    let channel =
        "<ChannelDescription DataType=\"0\" ChannelTag=\"0\" Resolution=\"16\" BytesInc=\"0\"/>";
    assert!(
        image.contains(channel),
        "the fixture holds the complete channel element"
    );
    for missing in ["DataType=\"0\" ", "Resolution=\"16\" ", "BytesInc=\"0\""] {
        let name = missing
            .split('=')
            .next()
            .expect("an attribute names itself");
        let element = channel.replace(missing, "");
        assert!(
            !element.contains(&format!("{name}=")),
            "the fixture drops the {name} attribute"
        );
        let stripped = image.replace(channel, &element);
        let inline = write_inline(&dir, &stripped, &payload);
        assert!(
            scenes(&inline).is_err(),
            "a channel without {name} is rejected"
        );
        std::fs::remove_file(&inline).unwrap();
    }
    let inline = write_inline(&dir, &image, &payload);
    assert!(
        scenes(&inline).is_ok(),
        "a channel with every attribute opens"
    );
}

#[test]
fn missing_references_fail_at_open() {
    let dir = dir("missing");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let xlif_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory Size=\"48\" MemoryBlockID=\"MemBlock_0\"><Block File=\"absent.lof\" Offset=\"0\" Size=\"48\"/></Memory></Element></LMSDataContainerHeader>"
    );
    let xlif = dir.join("img.xlif");
    std::fs::write(&xlif, xlif_xml).unwrap();
    assert!(scenes(&xlif).is_err(), "a missing LOF fails the XLIF open");
    let xlef = "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Project\"><Children><Reference File=\"absent.xlif\"/></Children></Element></LMSDataContainerHeader>";
    let xlef_path = dir.join("project.xlef");
    std::fs::write(&xlef_path, xlef).unwrap();
    assert!(
        scenes(&xlef_path).is_err(),
        "a missing XLIF fails the XLEF open"
    );
}

#[test]
fn lifext_direct_inherits_parent_block() {
    let dir = dir("lifext");
    let image = image_xml(
        &[ChannelSpec {
            inc: 0,
            tag: 0,
            data_type: 0,
            resolution: 16,
        }],
        2,
        1,
        2,
        1,
    );
    let values = plane_values(4000, 24);
    let payload = payload_u16(&values);
    let parent_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory MemoryBlockID=\"MemBlock_7\"/></Element></LMSDataContainerHeader>"
    );
    let parent = dir.join("exp.lif");
    std::fs::write(&parent, lif_file(&parent_xml, &[("MemBlock_7", &payload)])).unwrap();
    let ext_xml = format!(
        "<LMSDataContainerEnhancedHeader Version=\"1\"><ChildrenOf MemoryBlockID=\"MemBlock_7\"><Element Name=\"Wide\"><Data>{image}</Data><Memory MemoryBlockID=\"MemBlock_7\"/></Element></ChildrenOf></LMSDataContainerEnhancedHeader>"
    );
    let ext = dir.join("exp.lifext");
    std::fs::write(&ext, lif_file(&ext_xml, &[])).unwrap();
    assert_eq!(read_all(&ext, 0, 2), VoxelData::U16(values));
    std::fs::remove_file(&parent).unwrap();
    assert!(
        scenes(&ext).is_err(),
        "a lifext without its parent LIF fails to open"
    );
}

#[test]
fn flim_images_are_refused_by_name() {
    ledger();
    let dir = dir("flim");
    let image = concat!(
        "<SingleMoleculeDetection IsImage=\"true\"><Dataset><RawData><Dimensions>",
        "<Dimension><DimensionIdentifier>X</DimensionIdentifier><Size>4</Size></Dimension>",
        "<Dimension><DimensionIdentifier>Y</DimensionIdentifier><Size>3</Size></Dimension>",
        "<Dimension><DimensionIdentifier>Z</DimensionIdentifier><Size>1</Size></Dimension>",
        "<Dimension><DimensionIdentifier>C</DimensionIdentifier><Size>1</Size></Dimension>",
        "</Dimensions></RawData></Dataset></SingleMoleculeDetection>",
    );
    let path = write_inline(&dir, image, &[0u8; 24]);
    let error = match Image::open(&path, 0) {
        Ok(_) => panic!("the FLIM image must not open"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("FLIM"),
        "the rejection names FLIM: {error}"
    );
}
