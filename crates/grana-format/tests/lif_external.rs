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

fn tiff_gray16(width: u32, height: u32, pixels: &[u16]) -> Vec<u8> {
    assert_eq!(pixels.len(), (width * height) as usize);
    let data_offset = 8 + 2 + 9 * 12 + 4;
    let mut out = Vec::new();
    out.extend_from_slice(b"II");
    out.extend_from_slice(&42u16.to_le_bytes());
    out.extend_from_slice(&8u32.to_le_bytes());
    out.extend_from_slice(&9u16.to_le_bytes());
    let entry = |out: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32| {
        out.extend_from_slice(&tag.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    };
    entry(&mut out, 256, 4, 1, width);
    entry(&mut out, 257, 4, 1, height);
    entry(&mut out, 258, 3, 1, 16);
    entry(&mut out, 259, 3, 1, 1);
    entry(&mut out, 262, 3, 1, 1);
    entry(&mut out, 273, 4, 1, data_offset as u32);
    entry(&mut out, 277, 3, 1, 1);
    entry(&mut out, 278, 4, 1, height);
    entry(&mut out, 279, 4, 1, (pixels.len() * 2) as u32);
    out.extend_from_slice(&0u32.to_le_bytes());
    for pixel in pixels {
        out.extend_from_slice(&pixel.to_le_bytes());
    }
    out
}

fn image_xml(channels: &[(u64, u32, u32)], z: u32, t: u32) -> String {
    let plane = 24u64;
    let channel_xml = channels
        .iter()
        .map(|(inc, _, _)| {
            format!("<ChannelDescription DataType=\"0\" Resolution=\"16\" BytesInc=\"{inc}\"/>")
        })
        .collect::<String>();
    let t_inc = plane * u64::from(z) * channels.len() as u64;
    format!(
        "<Image><ImageDescription><Channels>{channel_xml}</Channels><Dimensions>\
         <DimensionDescription DimID=\"1\" NumberOfElements=\"4\" Origin=\"0\" Length=\"0.000003\" Unit=\"m\" BytesInc=\"2\"/>\
         <DimensionDescription DimID=\"2\" NumberOfElements=\"3\" Origin=\"0\" Length=\"0.000002\" Unit=\"m\" BytesInc=\"8\"/>\
         <DimensionDescription DimID=\"3\" NumberOfElements=\"{z}\" Origin=\"0\" Length=\"0.000001\" Unit=\"m\" BytesInc=\"24\"/>\
         <DimensionDescription DimID=\"4\" NumberOfElements=\"{t}\" Origin=\"0\" Length=\"0\" Unit=\"m\" BytesInc=\"{t_inc}\"/>\
         </Dimensions></ImageDescription></Image>"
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
    let image = Image::open(path, 0).expect("the fixture image opens");
    image
        .read_region(0, 0, channel, 0..4, 0..3, 0..z)
        .expect("the fixture region reads")
}

#[test]
fn xlif_lof_matches_inline_lif() {
    let dir = dir("xlif-lof");
    let image = image_xml(&[(0, 0, 0)], 2, 1);
    let values = plane_values(1000, 24);
    let payload = payload_u16(&values);
    let inline_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory MemoryBlockID=\"MemBlock_0\"/></Element></LMSDataContainerHeader>"
    );
    let inline = dir.join("inline.lif");
    std::fs::write(&inline, lif_file(&inline_xml, &[("MemBlock_0", &payload)])).unwrap();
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

fn ledger() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| grana_store::Budget::shared().set_total(1 << 30));
}

#[test]
fn xlif_tiff_frames_match_inline_lif() {
    ledger();
    let dir = dir("xlif-tiff");
    let image = image_xml(&[(0, 0, 0), (48, 0, 0)], 2, 1);
    let mut values = Vec::new();
    for plane in 0..4u16 {
        values.extend(plane_values(2000 + plane * 100, 12));
    }
    let payload = payload_u16(&values);
    let inline_xml = format!(
        "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Exp\"><Data>{image}</Data><Memory MemoryBlockID=\"MemBlock_0\"/></Element></LMSDataContainerHeader>"
    );
    let inline = dir.join("inline.lif");
    std::fs::write(&inline, lif_file(&inline_xml, &[("MemBlock_0", &payload)])).unwrap();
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
    let joined = values[24..].to_vec();
    assert_eq!(read_all(&xlif, 1, 2), VoxelData::U16(joined));
}

#[test]
fn xlef_collection_follows_xlif_and_xlcf() {
    let dir = dir("xlef");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let image = image_xml(&[(0, 0, 0)], 2, 1);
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
    let xlcf_xml = "<LMSDataContainerHeader Version=\"2\"><Element Name=\"Group\"><Data/></Element></LMSDataContainerHeader>";
    let _ = xlcf_xml;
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
fn missing_references_fail_at_open() {
    let dir = dir("missing");
    let image = image_xml(&[(0, 0, 0)], 2, 1);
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
    let image = image_xml(&[(0, 0, 0)], 2, 1);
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
