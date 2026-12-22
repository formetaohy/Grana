use std::io::Read;
use std::path::{Path, PathBuf};

use base64::Engine;
use flate2::read::ZlibDecoder;
use grana_graphics::Raster;

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn frame_file_name(index: usize) -> String {
    format!("frame-{index:04}.png")
}

fn sequence_frames(path: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut frames = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let candidate = entry.path();
        if candidate.is_file() && extension(&candidate) == "png" {
            frames.push(candidate);
        }
    }
    frames.sort();
    if frames.is_empty() {
        return Err(format!(
            "the frame sequence {} holds no png frame",
            path.display()
        ));
    }
    Ok(frames)
}

fn tiff_preview(path: &Path) -> Result<Raster, String> {
    let source = grana_image::Source::file(path.to_path_buf());
    let image = grana_image::Image::open_stored_with_cache(&source, None)
        .map_err(|error| format!("failed to open {}: {error}", path.display()))?;
    let pyramid = image.pyramid();
    let extent = pyramid.level(0).extent();
    if extent.z() != 1 {
        return Err(format!(
            "the tiff preview {} holds {} z planes where one is expected",
            path.display(),
            extent.z()
        ));
    }
    let channels = pyramid.channel_count();
    if !(3..=4).contains(&channels) {
        return Err(format!(
            "the tiff preview {} holds {channels} channels where three or four are expected",
            path.display()
        ));
    }
    let width = extent.x();
    let height = extent.y();
    let mut planes = Vec::with_capacity(channels);
    for channel in 0..channels {
        let data = image
            .read_region(0, 0, channel, &[0..width, 0..height, 0..1], image.warp())
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        let values: Vec<f32> = match &data {
            grana_core::VoxelData::U16(values) => values
                .iter()
                .map(|value| f32::from(*value) / f32::from(u16::MAX))
                .collect(),
            grana_core::VoxelData::U8(values) => values
                .iter()
                .map(|value| f32::from(*value) / f32::from(u8::MAX))
                .collect(),
            grana_core::VoxelData::F32(values) => values.clone(),
            _ => {
                return Err(format!(
                    "the tiff preview {} holds unsupported samples",
                    path.display()
                ));
            }
        };
        planes.push(values);
    }
    let count = width as usize * height as usize;
    let mut pixels = Vec::with_capacity(count * 4);
    for index in 0..count {
        let red = planes[0][index];
        let green = planes[1][index];
        let blue = planes[2][index];
        let alpha = planes.get(3).map_or(1.0, |plane| plane[index]);
        pixels.extend_from_slice(&[
            (red * 255.0).round().clamp(0.0, 255.0) as u8,
            (green * 255.0).round().clamp(0.0, 255.0) as u8,
            (blue * 255.0).round().clamp(0.0, 255.0) as u8,
            (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
        ]);
    }
    Ok(Raster::new(width, height, pixels))
}

fn svg_preview(path: &Path) -> Result<Raster, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let marker = "data:image/png;base64,";
    let start = text
        .find(marker)
        .ok_or_else(|| format!("the svg {} embeds no png preview", path.display()))?
        + marker.len();
    let end = text[start..]
        .find('"')
        .map(|offset| start + offset)
        .ok_or_else(|| format!("the svg {} has an unterminated preview", path.display()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&text[start..end])
        .map_err(|error| format!("the svg {} preview is not base64: {error}", path.display()))?;
    grana_graphics::decode(&bytes)
        .map_err(|error| format!("the svg {} preview is not a png: {error}", path.display()))
}

struct PdfImage<'a> {
    width: u32,
    height: u32,
    gray: bool,
    mask: Option<u32>,
    bytes: &'a [u8],
}

fn pdf_integer(text: &[u8], token: &str) -> Option<u32> {
    let position = text
        .windows(token.len())
        .position(|window| window == token.as_bytes())?;
    let rest = &text[position + token.len()..];
    let start = rest.iter().position(|byte| !byte.is_ascii_whitespace())?;
    let digits = rest[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .copied()
        .collect::<Vec<_>>();
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

fn pdf_objects(bytes: &[u8]) -> Result<Vec<(u32, &[u8])>, String> {
    let mut objects = Vec::new();
    let mut at = 0usize;
    while let Some(offset) = find(&bytes[at..], b" obj") {
        let header_end = at + offset;
        let line_start = bytes[..header_end]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |position| position + 1);
        let number = std::str::from_utf8(bytes[line_start..header_end].trim_ascii())
            .ok()
            .and_then(|text| text.split_whitespace().next())
            .and_then(|text| text.parse::<u32>().ok());
        let body_start = header_end + 4;
        let body_end = find(&bytes[body_start..], b"\nendobj")
            .map(|position| body_start + position)
            .unwrap_or(bytes.len());
        if let Some(number) = number {
            objects.push((number, &bytes[body_start..body_end]));
        }
        at = body_end.min(bytes.len());
        if at == bytes.len() {
            break;
        }
        at += b"\nendobj".len();
    }
    Ok(objects)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn inflate(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    ZlibDecoder::new(bytes)
        .read_to_end(&mut out)
        .map_err(|error| format!("the pdf image stream is not deflate: {error}"))?;
    Ok(out)
}

fn pdf_stream(body: &[u8]) -> Result<&[u8], String> {
    let start =
        find(body, b"stream\n").ok_or_else(|| "the pdf image has no stream".to_string())? + 7;
    let length = pdf_integer(&body[..start], "/Length").unwrap_or(0) as usize;
    let end = start
        .checked_add(length)
        .filter(|end| *end <= body.len())
        .ok_or_else(|| "the pdf image stream is truncated".to_string())?;
    Ok(&body[start..end])
}

fn pdf_image(body: &[u8]) -> Option<PdfImage<'_>> {
    let header_end = find(body, b"stream\n")?;
    let header = &body[..header_end];
    find(header, b"/Subtype /Image")?;
    let width = pdf_integer(header, "/Width")?;
    let height = pdf_integer(header, "/Height")?;
    let gray = find(header, b"/DeviceGray").is_some();
    let mask = pdf_integer(header, "/SMask");
    let stream = pdf_stream(body).ok()?;
    Some(PdfImage {
        width,
        height,
        gray,
        mask,
        bytes: stream,
    })
}

fn pdf_preview(path: &Path) -> Result<Raster, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let objects = pdf_objects(&bytes)?;
    let mut masks = std::collections::BTreeMap::new();
    let mut images = Vec::new();
    for (number, body) in &objects {
        let Some(image) = pdf_image(body) else {
            continue;
        };
        if image.gray && image.mask.is_none() {
            masks.insert(*number, image);
        } else {
            images.push((*number, image));
        }
    }
    let Some(primary) = images.iter().max_by(|left, right| {
        (left.1.width as u64 * left.1.height as u64)
            .cmp(&(right.1.width as u64 * right.1.height as u64))
    }) else {
        return Err(format!(
            "the pdf {} embeds no image preview",
            path.display()
        ));
    };
    let image = &primary.1;
    let color = inflate(image.bytes)?;
    let channels = if image.gray { 1 } else { 3 };
    let count = image.width as usize * image.height as usize;
    if color.len() < count * channels {
        return Err(format!(
            "the pdf {} image payload is truncated",
            path.display()
        ));
    }
    let alpha = match image.mask.and_then(|number| masks.get(&number)) {
        Some(mask) => {
            let bytes = inflate(mask.bytes)?;
            if bytes.len() < count {
                return Err(format!(
                    "the pdf {} alpha mask is truncated",
                    path.display()
                ));
            }
            Some(bytes)
        }
        None => None,
    };
    let mut pixels = Vec::with_capacity(count * 4);
    for index in 0..count {
        let (red, green, blue) = if image.gray {
            let value = color[index];
            (value, value, value)
        } else {
            (color[index * 3], color[index * 3 + 1], color[index * 3 + 2])
        };
        let alpha = alpha.as_ref().map_or(255, |mask| mask[index]);
        pixels.extend_from_slice(&[red, green, blue, alpha]);
    }
    Ok(Raster::new(image.width, image.height, pixels))
}

fn movie_preview(path: &Path) -> Result<Vec<Raster>, String> {
    let frames = grana_video::decode_frames(path).map_err(|error| error.to_string())?;
    if frames.is_empty() {
        return Err(format!("the movie {} holds no frame", path.display()));
    }
    Ok(frames
        .into_iter()
        .map(|frame| {
            let [width, height] = frame.size();
            Raster::new(width, height, frame.rgba().to_vec())
        })
        .collect())
}

pub fn frames(path: &Path) -> Result<Vec<Raster>, String> {
    if path.is_dir() {
        let frames = sequence_frames(path)?;
        return frames
            .iter()
            .map(|frame| {
                grana_graphics::read(frame)
                    .map_err(|error| format!("failed to read {}: {error}", frame.display()))
            })
            .collect();
    }
    if !path.exists() {
        return Err(format!(
            "the rendered output {} does not exist",
            path.display()
        ));
    }
    match extension(path).as_str() {
        "png" => grana_graphics::read(path)
            .map(|raster| vec![raster])
            .map_err(|error| format!("failed to read {}: {error}", path.display())),
        "tif" | "tiff" => tiff_preview(path).map(|raster| vec![raster]),
        "svg" => svg_preview(path).map(|raster| vec![raster]),
        "pdf" => pdf_preview(path).map(|raster| vec![raster]),
        "mp4" | "mov" => movie_preview(path),
        other => Err(format!(
            "the output {} has unsupported preview format `{other}`",
            path.display()
        )),
    }
}

fn write_png(path: &Path, raster: &Raster) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
    }
    grana_graphics::write(path, raster)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}

pub fn write_reference(path: &Path, frames: &[Raster]) -> Result<(), String> {
    if frames.is_empty() {
        return Err("a reference image holds at least one frame".to_string());
    }
    if frames.len() == 1 {
        if path.is_dir() {
            for entry in sequence_frames(path)? {
                let _ = std::fs::remove_file(entry);
            }
        }
        return write_png(path, &frames[0]);
    }
    if path.is_file() {
        return Err(format!(
            "the reference {} is a file where a frame folder is expected",
            path.display()
        ));
    }
    std::fs::create_dir_all(path)
        .map_err(|error| format!("failed to create {}: {error}", path.display()))?;
    let entries = std::fs::read_dir(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("frame-") && name.ends_with(".png") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    for (index, frame) in frames.iter().enumerate() {
        write_png(&path.join(frame_file_name(index)), frame)?;
    }
    Ok(())
}
