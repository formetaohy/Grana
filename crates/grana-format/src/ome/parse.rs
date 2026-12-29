use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::ome::image::{Channel, Image, Plane, StagePosition, TiffData};

pub struct Metadata {
    pub images: Vec<Image>,
    pub binary_only: bool,
    pub uuid: Option<String>,
}

pub fn parse(xml: &str) -> Result<Metadata, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut images: Vec<Image> = Vec::new();
    let mut binary_only = false;
    let mut uuid = None;
    let mut depth = 0usize;
    let mut ome_depth = None;
    let mut image_depth = None;
    let mut pending: Option<TiffData> = None;
    let mut annotation: Option<Annotation> = None;
    let mut uuid_text: Option<String> = None;
    loop {
        let event = reader.read_event().map_err(|error| error.to_string())?;
        match event {
            Event::Start(start) => {
                depth += 1;
                let name = start.name();
                let name = name.local_name();
                if name.as_ref() == b"Image" {
                    if image_depth.is_none() && ome_depth.is_some_and(|root| depth == root + 1) {
                        image_depth = Some(depth);
                        images.push(series(&start)?);
                    }
                } else if image_depth.is_some() {
                    let series = images.last_mut().expect("an Image element opened a series");
                    element(&start, series, &mut pending)?;
                } else if name.as_ref() == b"BinaryOnly"
                    && ome_depth.is_some_and(|root| depth == root + 1)
                {
                    binary_only = true;
                } else if name.as_ref() == b"OME" && ome_depth.is_none() {
                    ome_depth = Some(depth);
                    if uuid.is_none() {
                        uuid = attribute(&start, b"UUID")?;
                    }
                }
                if name.as_ref() == b"MapAnnotation" {
                    annotation = Some(Annotation::new());
                } else if let Some(held) = annotation.as_mut() {
                    held.enter(name.as_ref());
                }
                if name.as_ref() == b"UUID" && pending.is_some() {
                    uuid_text = Some(String::new());
                }
            }
            Event::Empty(start) => {
                let name = start.name();
                let name = name.local_name();
                if name.as_ref() == b"Image" {
                    if image_depth.is_none() && ome_depth.is_some_and(|root| depth == root) {
                        images.push(series(&start)?);
                    }
                } else if image_depth.is_some() {
                    let series = images.last_mut().expect("an Image element opened a series");
                    element(&start, series, &mut pending)?;
                    if name.as_ref() == b"TiffData"
                        && let Some(block) = pending.take()
                    {
                        series.tiff_data.push(block);
                    }
                } else if name.as_ref() == b"BinaryOnly"
                    && ome_depth.is_some_and(|root| depth == root)
                {
                    binary_only = true;
                } else if name.as_ref() == b"OME" && ome_depth.is_none() {
                    ome_depth = Some(depth);
                    if uuid.is_none() {
                        uuid = attribute(&start, b"UUID")?;
                    }
                }
            }
            Event::Text(text) => {
                let decoded = text.decode().map_err(|error| error.to_string())?;
                let value =
                    quick_xml::escape::unescape(&decoded).map_err(|error| error.to_string())?;
                capture(&mut uuid_text, &mut annotation, &value);
            }
            Event::GeneralRef(reference) => {
                let name = reference.decode().map_err(|error| error.to_string())?;
                let held = format!("&{name};");
                let value =
                    quick_xml::escape::unescape(&held).map_err(|error| error.to_string())?;
                capture(&mut uuid_text, &mut annotation, &value);
            }
            Event::End(end) => {
                let name = end.name();
                let name = name.local_name();
                if name.as_ref() == b"UUID"
                    && let Some(held) = uuid_text.take()
                    && let Some(block) = pending.as_mut()
                {
                    let held = held.trim();
                    if !held.is_empty() {
                        block.uuid = Some(held.to_string());
                    }
                }
                if image_depth.is_some() && name.as_ref() == b"TiffData" {
                    let series = images.last_mut().expect("an Image element opened a series");
                    if let Some(block) = pending.take() {
                        series.tiff_data.push(block);
                    }
                }
                if image_depth == Some(depth) && name.as_ref() == b"Image" {
                    image_depth = None;
                }
                if ome_depth == Some(depth) && name.as_ref() == b"OME" {
                    ome_depth = None;
                }
                if name.as_ref() == b"MapAnnotation"
                    && let Some(held) = annotation.take()
                {
                    held.commit(&mut images)?;
                } else if let Some(held) = annotation.as_mut() {
                    held.leave(name.as_ref());
                }
                depth = depth.saturating_sub(1);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if let (Some(series), Some(block)) = (images.last_mut(), pending) {
        series.tiff_data.push(block);
    }
    Ok(Metadata {
        images,
        binary_only,
        uuid,
    })
}

fn capture(uuid: &mut Option<String>, annotation: &mut Option<Annotation>, value: &str) {
    if let Some(held) = uuid.as_mut() {
        held.push_str(value);
    }
    if let Some(held) = annotation.as_mut() {
        held.text(value);
    }
}

struct Annotation {
    pairs: Vec<(String, String)>,
    key: Option<String>,
    capturing: bool,
    text: String,
}

impl Annotation {
    fn new() -> Self {
        Self {
            pairs: Vec::new(),
            key: None,
            capturing: false,
            text: String::new(),
        }
    }

    fn enter(&mut self, name: &[u8]) {
        if matches!(name, b"M" | b"S") {
            self.capturing = true;
            self.text.clear();
        }
    }

    fn leave(&mut self, name: &[u8]) {
        match name {
            b"M" => {
                self.capturing = false;
                self.key = Some(self.text.trim().to_string());
            }
            b"S" => {
                self.capturing = false;
                if let Some(key) = self.key.take() {
                    self.pairs.push((key, self.text.clone()));
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, value: &str) {
        if self.capturing {
            self.text.push_str(value);
        }
    }

    fn commit(self, images: &mut [Image]) -> Result<(), String> {
        let marked = self
            .pairs
            .iter()
            .any(|(key, value)| key == "grana" && value == "1");
        if !marked {
            return Ok(());
        }
        let index = self
            .pairs
            .iter()
            .find(|(key, _)| key == "image")
            .and_then(|(_, value)| value.parse::<usize>().ok())
            .ok_or_else(|| "a grana annotation names no image".to_string())?;
        let image = images
            .get_mut(index)
            .ok_or_else(|| format!("a grana annotation names the missing image {index}"))?;
        for (key, value) in self.pairs {
            if key != "grana" && key != "image" {
                image.annotations.push((key, value));
            }
        }
        Ok(())
    }
}

fn series(start: &BytesStart) -> Result<Image, String> {
    Ok(Image {
        name: attribute(start, b"Name")?,
        ..Image::default()
    })
}

fn element(
    start: &BytesStart,
    ome: &mut Image,
    pending: &mut Option<TiffData>,
) -> Result<(), String> {
    match start.name().local_name().as_ref() {
        b"BinaryOnly" => {
            ome.binary_only = true;
            Ok(())
        }
        b"Pixels" => pixels(start, ome),
        b"Channel" => channel(start, ome),
        b"Plane" => plane(start, ome),
        b"TiffData" => {
            let ifd = integer_attribute(start, b"IFD")?;
            *pending = Some(TiffData {
                ifd: ifd.unwrap_or(0),
                z: integer_attribute(start, b"FirstZ")?.unwrap_or(0),
                c: integer_attribute(start, b"FirstC")?.unwrap_or(0),
                t: integer_attribute(start, b"FirstT")?.unwrap_or(0),
                planes: integer_attribute(start, b"PlaneCount")?
                    .unwrap_or(u32::from(ifd.is_some())),
                file: attribute(start, b"FileName")?,
                uuid: None,
            });
            Ok(())
        }
        b"UUID" => {
            let Some(name) = attribute(start, b"FileName")? else {
                return Ok(());
            };
            if let Some(block) = pending.as_mut() {
                block.file.get_or_insert(name);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn pixels(start: &BytesStart, ome: &mut Image) -> Result<(), String> {
    ome.dimension_order = attribute(start, b"DimensionOrder")?;
    ome.size_x = integer_attribute(start, b"SizeX")?;
    ome.size_y = integer_attribute(start, b"SizeY")?;
    ome.size_z = integer_attribute(start, b"SizeZ")?;
    ome.size_c = integer_attribute(start, b"SizeC")?;
    ome.size_t = integer_attribute(start, b"SizeT")?;
    ome.physical[0] = length_attribute(start, b"PhysicalSizeX", b"PhysicalSizeXUnit")?;
    ome.physical[1] = length_attribute(start, b"PhysicalSizeY", b"PhysicalSizeYUnit")?;
    ome.physical[2] = length_attribute(start, b"PhysicalSizeZ", b"PhysicalSizeZUnit")?;
    ome.interval = time_attribute(start)?;
    Ok(())
}

fn channel(start: &BytesStart, ome: &mut Image) -> Result<(), String> {
    let name = attribute(start, b"Name")?;
    let tint = match attribute(start, b"Color")? {
        Some(color) => {
            let value = color
                .parse::<i32>()
                .map_err(|error| format!("the channel color `{color}` is invalid: {error}"))?
                as u32;
            Some([
                f32::from((value >> 16) as u8) / 255.0,
                f32::from((value >> 8) as u8) / 255.0,
                f32::from(value as u8) / 255.0,
            ])
            .filter(|tint| tint.iter().any(|component| *component > 0.0))
        }
        None => None,
    };
    ome.channels.push(Channel {
        illumination_type: attribute(start, b"IlluminationType")?,
        contrast_method: attribute(start, b"ContrastMethod")?,
        acquisition_mode: attribute(start, b"AcquisitionMode")?,
        name,
        tint,
    });
    Ok(())
}

fn plane(start: &BytesStart, ome: &mut Image) -> Result<(), String> {
    let mut position = [None; 3];
    for (axis, (name, unit)) in [
        (b"PositionX", b"PositionXUnit"),
        (b"PositionY", b"PositionYUnit"),
        (b"PositionZ", b"PositionZUnit"),
    ]
    .into_iter()
    .enumerate()
    {
        position[axis] = point_attribute(start, name, unit)?;
    }
    ome.planes.push(Plane {
        z: integer_attribute(start, b"TheZ")?.unwrap_or(0),
        c: integer_attribute(start, b"TheC")?.unwrap_or(0),
        t: integer_attribute(start, b"TheT")?.unwrap_or(0),
        position,
    });
    Ok(())
}

fn attribute(start: &BytesStart, name: &[u8]) -> Result<Option<String>, String> {
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| error.to_string())?;
        if attribute.key.local_name().as_ref() == name {
            let value = attribute
                .normalized_value(Default::default())
                .map_err(|error| error.to_string())?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

fn integer_attribute(start: &BytesStart, name: &[u8]) -> Result<Option<u32>, String> {
    let Some(text) = attribute(start, name)? else {
        return Ok(None);
    };
    let value = text
        .parse::<u32>()
        .map_err(|error| format!("the OME attribute `{}` is invalid: {error}", label(name)))?;
    Ok(Some(value))
}

fn length_attribute(start: &BytesStart, name: &[u8], unit: &[u8]) -> Result<Option<f32>, String> {
    let Some(text) = attribute(start, name)? else {
        return Ok(None);
    };
    let value = text
        .parse::<f32>()
        .map_err(|error| format!("the OME attribute `{}` is invalid: {error}", label(name)))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!(
            "the OME {} is not a positive number",
            label(name).to_lowercase()
        ));
    }
    if value == 0.0 {
        return Ok(None);
    }
    let unit = attribute(start, unit)?;
    if unit.as_deref().is_some_and(pixel_unit) {
        return Ok(None);
    }
    space(value, unit.as_deref()).map(Some)
}

fn pixel_unit(unit: &str) -> bool {
    matches!(unit, "pixel" | "pixels" | "px")
}

fn point_attribute(
    start: &BytesStart,
    name: &[u8],
    unit: &[u8],
) -> Result<Option<StagePosition>, String> {
    let Some(text) = attribute(start, name)? else {
        return Ok(None);
    };
    let value = text
        .parse::<f32>()
        .map_err(|error| format!("the OME attribute `{}` is invalid: {error}", label(name)))?;
    if !value.is_finite() {
        return Err("the OME plane position is not a finite number".to_string());
    }
    let unit = attribute(start, unit)?;
    point(value, unit.as_deref()).map(Some)
}

fn time_attribute(start: &BytesStart) -> Result<Option<f32>, String> {
    let Some(text) = attribute(start, b"TimeIncrement")? else {
        return Ok(None);
    };
    let value = text
        .parse::<f32>()
        .map_err(|error| format!("the OME time increment is invalid: {error}"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!(
            "the OME time increment is not a positive number: `{text}`"
        ));
    }
    if value == 0.0 {
        return Ok(None);
    }
    let unit = attribute(start, b"TimeIncrementUnit")?;
    duration(value, unit.as_deref()).map(Some)
}

fn space(value: f32, unit: Option<&str>) -> Result<f32, String> {
    positive(value * length_unit(unit)?, "physical size")
}

fn point(value: f32, unit: Option<&str>) -> Result<StagePosition, String> {
    let unit = unit.unwrap_or("reference frame");
    if unit == "reference frame" || pixel_unit(unit) {
        return Ok(StagePosition::ReferenceFrame(value));
    }
    let scaled = value * length_unit(Some(unit))?;
    if !scaled.is_finite() {
        return Err("the OME plane position is not a finite number".to_string());
    }
    Ok(StagePosition::Micrometres(scaled))
}

pub fn length_unit(unit: Option<&str>) -> Result<f32, String> {
    Ok(match unit.unwrap_or("µm") {
        "µm" | "μm" | "um" | "micrometer" | "micrometers" | "micrometre" | "micrometres" => 1.0,
        "nm" | "nanometer" | "nanometers" | "nanometre" | "nanometres" => 1e-3,
        "pm" | "picometer" | "picometers" | "picometre" | "picometres" => 1e-6,
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => 1e3,
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => 1e4,
        "dm" | "decimeter" | "decimeters" | "decimetre" | "decimetres" => 1e5,
        "m" | "meter" | "meters" | "metre" | "metres" => 1e6,
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => 1e9,
        "Å" | "angstrom" | "angstroms" => 1e-4,
        "in" | "inch" | "inches" => 25_400.0,
        "ft" | "foot" | "feet" => 304_800.0,
        "mil" | "thou" => 25.4,
        other => return Err(format!("the physical unit `{other}` is not supported")),
    })
}

fn duration(value: f32, unit: Option<&str>) -> Result<f32, String> {
    let factor = match unit.unwrap_or("s") {
        "s" | "second" | "seconds" => 1.0,
        "ms" | "millisecond" | "milliseconds" => 1e-3,
        "µs" | "μs" | "us" | "microsecond" | "microseconds" => 1e-6,
        "ns" | "nanosecond" | "nanoseconds" => 1e-9,
        "min" | "minute" | "minutes" => 60.0,
        "h" | "hour" | "hours" => 3600.0,
        other => return Err(format!("the time unit `{other}` is not supported")),
    };
    positive(value * factor, "time increment")
}

fn positive(value: f32, label: &str) -> Result<f32, String> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(format!("the OME {label} is not a positive number"))
    }
}

fn label(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_size_pixel_units_are_uncalibrated() {
        let xml = r#"<OME><Image ID="Image:0"><Pixels DimensionOrder="XYCZT" SizeX="4" SizeY="4" SizeC="1" SizeT="1" SizeZ="1" PhysicalSizeX="0.325" PhysicalSizeXUnit="pixel" PhysicalSizeY="0.5" PhysicalSizeYUnit="nm" PhysicalSizeZ="0" PhysicalSizeZUnit="µm"><Channel ID="Channel:0:0"/><Plane TheZ="0" TheC="0" TheT="0" PositionX="12" PositionXUnit="pixel"/></Pixels></Image></OME>"#;
        let parsed = parse(xml).unwrap();
        let image = &parsed.images[0];
        assert_eq!(image.physical[0], None);
        assert!((image.physical[1].unwrap() - 0.0005).abs() < 1.0e-9);
        assert_eq!(image.physical[2], None);
        assert!(matches!(
            image.planes[0].position[0],
            Some(StagePosition::ReferenceFrame(12.0))
        ));
    }
}
