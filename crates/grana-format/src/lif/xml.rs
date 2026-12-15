use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::lif::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
    Z,
    T,
    Lambda,
    Rotation,
    XtSlices,
    TSlices,
    Mosaic,
    Other(u32),
}

impl Axis {
    pub(crate) fn from_dim_id(id: u32) -> Self {
        match id {
            1 => Axis::X,
            2 => Axis::Y,
            3 => Axis::Z,
            4 => Axis::T,
            5 => Axis::Lambda,
            6 => Axis::Rotation,
            7 => Axis::XtSlices,
            8 => Axis::TSlices,
            10 => Axis::Mosaic,
            other => Axis::Other(other),
        }
    }

    pub(crate) fn name(self) -> String {
        match self {
            Axis::X => "x".into(),
            Axis::Y => "y".into(),
            Axis::Z => "z".into(),
            Axis::T => "t".into(),
            Axis::Lambda => "lambda".into(),
            Axis::Rotation => "rotation".into(),
            Axis::XtSlices => "xt_slices".into(),
            Axis::TSlices => "t_slices".into(),
            Axis::Mosaic => "mosaic".into(),
            Axis::Other(9) => "excitation_lambda".into(),
            Axis::Other(11) => "loop".into(),
            Axis::Other(n) => format!("dim{n}"),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DimensionDesc {
    pub(crate) axis: Axis,
    pub(crate) count: u32,
    pub(crate) origin: f64,
    pub(crate) length: f64,
    pub(crate) unit: String,
    pub(crate) bytes_inc: u64,
}

impl DimensionDesc {
    pub(crate) fn step(&self) -> Option<f64> {
        if self.count > 1 && self.length.is_finite() {
            Some((self.length / f64::from(self.count - 1)).abs())
        } else {
            None
        }
    }

    pub(crate) fn coordinate(&self, index: u32) -> f64 {
        if self.count > 1 {
            self.origin + self.length * f64::from(index) / f64::from(self.count - 1)
        } else {
            self.origin
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChannelDesc {
    pub(crate) data_type: u32,
    pub(crate) resolution_bits: u32,
    pub(crate) bytes_inc: u64,
    pub(crate) lut_name: String,
    pub(crate) dye_name: Option<String>,
    pub(crate) channel_tag: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TilePosition {
    pub(crate) field_x: Option<i64>,
    pub(crate) field_y: Option<i64>,
    pub(crate) pos_x: Option<f64>,
    pub(crate) pos_y: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TileScan {
    pub(crate) flip_x: bool,
    pub(crate) flip_y: bool,
    pub(crate) swap_xy: bool,
    pub(crate) tiles: Vec<TilePosition>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LambdaWindows {
    pub(crate) begin_nm: f64,
    pub(crate) step_nm: f64,
    pub(crate) bandwidth_nm: f64,
    pub(crate) step_count: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Hardware {
    pub(crate) acquisition_mode: Option<String>,
    pub(crate) lambda_windows: Option<LambdaWindows>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Flim {
    pub(crate) dims: Vec<(String, u32)>,
}

impl Flim {
    pub(crate) fn size(&self, id: &str) -> u32 {
        self.dims
            .iter()
            .find(|(held, _)| held == id)
            .map_or(1, |(_, n)| (*n).max(1))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct FrameRef {
    pub(crate) file: String,
    pub(crate) offset: Option<u64>,
    pub(crate) size: Option<u64>,
}

#[derive(Clone, Debug)]
pub(crate) enum External {
    Frames(Vec<FrameRef>),
    Blocks(Vec<FrameRef>),
}

#[derive(Clone, Debug)]
pub(crate) struct ImageNode {
    pub(crate) path: String,
    pub(crate) memory_block_id: String,
    pub(crate) channels: Vec<ChannelDesc>,
    pub(crate) dimensions: Vec<DimensionDesc>,
    pub(crate) hardware: Hardware,
    pub(crate) tile_scan: Option<TileScan>,
    pub(crate) flim: Option<Flim>,
    pub(crate) external: Option<External>,
}

impl ImageNode {
    pub(crate) fn dim(&self, axis: Axis) -> Option<&DimensionDesc> {
        self.dimensions.iter().find(|dim| dim.axis == axis)
    }

    pub(crate) fn count(&self, axis: Axis) -> u32 {
        self.dim(axis).map_or(1, |dim| dim.count.max(1))
    }

    pub(crate) fn inc(&self, axis: Axis) -> u64 {
        self.dim(axis).map_or(0, |dim| dim.bytes_inc)
    }
}

type Attrs = Vec<(String, String)>;

fn attr<'a>(attrs: &'a Attrs, name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn attr_f64(attrs: &Attrs, name: &str) -> Result<Option<f64>, String> {
    match attr(attrs, name) {
        None => Ok(None),
        Some(value) => value.trim().parse().map(Some).map_err(|error| {
            format!("the LIF attribute `{name}={value}` is not a number: {error}")
        }),
    }
}

fn attr_u32(attrs: &Attrs, name: &str) -> Result<Option<u32>, String> {
    match attr(attrs, name) {
        None => Ok(None),
        Some(value) => value.trim().parse().map(Some).map_err(|error| {
            format!("the LIF attribute `{name}={value}` is not a number: {error}")
        }),
    }
}

fn attr_u64(attrs: &Attrs, name: &str) -> Result<Option<u64>, String> {
    match attr(attrs, name) {
        None => Ok(None),
        Some(value) => value.trim().parse().map(Some).map_err(|error| {
            format!("the LIF attribute `{name}={value}` is not a number: {error}")
        }),
    }
}

fn attr_i64(attrs: &Attrs, name: &str) -> Result<Option<i64>, String> {
    match attr(attrs, name) {
        None => Ok(None),
        Some(value) => value.trim().parse().map(Some).map_err(|error| {
            format!("the LIF attribute `{name}={value}` is not a number: {error}")
        }),
    }
}

enum Ev {
    Start(String, Attrs),
    Empty(String, Attrs),
    End,
    Text(String),
    Eof,
}

pub(crate) struct Parser<'a> {
    reader: Reader<&'a [u8]>,
    path: &'a Path,
}

pub(crate) fn references(xml: &str, path: &Path) -> Result<(Option<String>, Vec<String>), Error> {
    let mut parser = Parser {
        reader: Reader::from_str(xml),
        path,
    };
    parser.reader.config_mut().trim_text(true);
    let mut root_name: Option<String> = None;
    let mut files = Vec::new();
    loop {
        match parser.next()? {
            Ev::Start(name, attrs) | Ev::Empty(name, attrs) => {
                if name == "Element" && root_name.is_none() {
                    root_name = attr(&attrs, "Name").map(str::to_string);
                }
                if name == "Reference"
                    && let Some(file) = attr(&attrs, "File").filter(|value| !value.is_empty())
                {
                    files.push(file.to_string());
                }
            }
            Ev::Eof => return Ok((root_name, files)),
            _ => {}
        }
    }
}

pub(crate) fn parse(xml: &str, path: &Path) -> Result<Vec<ImageNode>, Error> {
    let mut parser = Parser {
        reader: Reader::from_str(xml),
        path,
    };
    parser.reader.config_mut().trim_text(true);
    let mut out = Vec::new();
    loop {
        match parser.next()? {
            Ev::Start(name, attrs) if name == "Element" => {
                parser.walk_element(&attrs, "", &mut out)?;
            }
            Ev::Start(name, attrs) if name == "ChildrenOf" => {
                let parent = attr(&attrs, "MemoryBlockID").unwrap_or("").to_string();
                parser.walk_children_of(&parent, &mut out)?;
            }
            Ev::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

impl Parser<'_> {
    fn fault(&self, detail: impl Into<String>) -> Error {
        crate::error::Error::metadata(crate::error::Format::Lif, self.path, detail.into())
    }

    fn next(&mut self) -> Result<Ev, Error> {
        loop {
            match self.reader.read_event() {
                Ok(Event::Start(start)) => {
                    let name = local_name(&start);
                    let attrs = attributes(&start, self.path)?;
                    return Ok(Ev::Start(name, attrs));
                }
                Ok(Event::Empty(start)) => {
                    let name = local_name(&start);
                    let attrs = attributes(&start, self.path)?;
                    return Ok(Ev::Empty(name, attrs));
                }
                Ok(Event::End(_)) => return Ok(Ev::End),
                Ok(Event::Text(text)) => {
                    let text = text
                        .decode()
                        .map_err(|error| self.fault(error.to_string()))?
                        .into_owned();
                    return Ok(Ev::Text(text));
                }
                Ok(Event::Eof) => return Ok(Ev::Eof),
                Ok(_) => {}
                Err(error) => {
                    return Err(self.fault(format!("the XML header does not parse: {error}")));
                }
            }
        }
    }

    fn skip_rest(&mut self, name: &str) -> Result<(), Error> {
        let mut depth = 1usize;
        loop {
            match self.next()? {
                Ev::Start(held, _) if held == name => depth += 1,
                Ev::Start(_, _) => depth += 1,
                Ev::End => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(());
                    }
                }
                Ev::Eof => return Err(self.fault("the XML header ends inside an element")),
                _ => {}
            }
        }
    }

    fn capture_rest(&mut self, name: String, attrs: Attrs) -> Result<Node, Error> {
        let mut node = Node {
            name,
            attrs,
            children: Vec::new(),
            text: String::new(),
        };
        loop {
            match self.next()? {
                Ev::Start(name, attrs) => {
                    let child = self.capture_rest(name, attrs)?;
                    node.children.push(child);
                }
                Ev::Empty(name, attrs) => node.children.push(Node {
                    name,
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                }),
                Ev::Text(text) => node.text.push_str(&text),
                Ev::End => return Ok(node),
                Ev::Eof => return Err(self.fault("the XML header ends inside an element")),
            }
        }
    }

    fn walk_children_of(&mut self, parent: &str, out: &mut Vec<ImageNode>) -> Result<(), Error> {
        loop {
            match self.next()? {
                Ev::Start(name, attrs) if name == "Element" => {
                    self.walk_element(&attrs, parent, out)?;
                }
                Ev::Start(name, _) => self.skip_rest(&name)?,
                Ev::End => return Ok(()),
                Ev::Eof => return Err(self.fault("the XML header ends inside ChildrenOf")),
                _ => {}
            }
        }
    }

    fn walk_element(
        &mut self,
        attrs: &Attrs,
        parent_path: &str,
        out: &mut Vec<ImageNode>,
    ) -> Result<(), Error> {
        let name = attr(attrs, "Name").unwrap_or("").to_string();
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        let mut pending: Option<ImageNode> = None;
        let mut memory_id: Option<String> = None;
        let mut external: Option<External> = None;
        loop {
            match self.next()? {
                Ev::Start(name, _) if name == "Data" => {
                    pending = self.parse_data(&path)?;
                }
                Ev::Start(name, attrs) if name == "Memory" => {
                    let (id, refs) = self.parse_memory(&attrs)?;
                    memory_id = Some(id);
                    external = refs;
                }
                Ev::Empty(name, attrs) if name == "Memory" => {
                    memory_id = Some(attr(&attrs, "MemoryBlockID").unwrap_or("").to_string());
                }
                Ev::Start(name, _) if name == "Children" => {
                    self.flush(&mut pending, &memory_id, &external, out);
                    self.walk_children(&path, out)?;
                }
                Ev::End => {
                    self.flush(&mut pending, &memory_id, &external, out);
                    return Ok(());
                }
                Ev::Eof => return Err(self.fault("the XML header ends inside an element")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn flush(
        &self,
        pending: &mut Option<ImageNode>,
        memory_id: &Option<String>,
        external: &Option<External>,
        out: &mut Vec<ImageNode>,
    ) {
        if let Some(mut node) = pending.take() {
            if let Some(id) = memory_id {
                node.memory_block_id = id.clone();
            }
            if external.is_some() {
                node.external = external.clone();
            }
            out.push(node);
        }
    }

    fn parse_memory(&mut self, attrs: &Attrs) -> Result<(String, Option<External>), Error> {
        let id = attr(attrs, "MemoryBlockID").unwrap_or("").to_string();
        let mut frames = Vec::new();
        let mut blocks = Vec::new();
        fn reference(parser: &mut Parser<'_>, attrs: &Attrs) -> Result<FrameRef, Error> {
            let file = attr(attrs, "File")
                .filter(|value| !value.is_empty())
                .ok_or_else(|| parser.fault("the LIF frame reference holds no `File` attribute"))?
                .to_string();
            Ok(FrameRef {
                file,
                offset: attr_u64(attrs, "Offset").map_err(|detail| parser.fault(detail))?,
                size: attr_u64(attrs, "Size").map_err(|detail| parser.fault(detail))?,
            })
        }
        loop {
            match self.next()? {
                Ev::Empty(name, attrs) if name == "Frame" => {
                    frames.push(reference(self, &attrs)?);
                }
                Ev::Empty(name, attrs) if name == "Block" => {
                    blocks.push(reference(self, &attrs)?);
                }
                Ev::Start(name, attrs) if name == "Frame" => {
                    frames.push(reference(self, &attrs)?);
                    self.skip_rest(&name)?;
                }
                Ev::Start(name, attrs) if name == "Block" => {
                    blocks.push(reference(self, &attrs)?);
                    self.skip_rest(&name)?;
                }
                Ev::End => break,
                Ev::Eof => return Err(self.fault("the XML header ends inside a memory element")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
        let external = match (frames.is_empty(), blocks.is_empty()) {
            (true, true) => None,
            (false, true) => Some(External::Frames(frames)),
            (true, false) => Some(External::Blocks(blocks)),
            (false, false) => {
                return Err(self.fault("the LIF memory holds both Frame and Block references"));
            }
        };
        Ok((id, external))
    }

    fn walk_children(&mut self, path: &str, out: &mut Vec<ImageNode>) -> Result<(), Error> {
        loop {
            match self.next()? {
                Ev::Start(name, attrs) if name == "Element" => {
                    self.walk_element(&attrs, path, out)?;
                }
                Ev::Start(name, _) => self.skip_rest(&name)?,
                Ev::End => return Ok(()),
                Ev::Eof => return Err(self.fault("the XML header ends inside Children")),
                _ => {}
            }
        }
    }

    fn parse_data(&mut self, path: &str) -> Result<Option<ImageNode>, Error> {
        let mut found: Option<ImageNode> = None;
        loop {
            match self.next()? {
                Ev::Start(name, _) if name == "Image" => {
                    let node = self.parse_image(path)?;
                    if found.is_some() && node.is_some() {
                        return Err(self.fault("the LIF data holds more than one image"));
                    }
                    if found.is_none() {
                        found = node;
                    }
                }
                Ev::Start(name, attrs) if name == "SingleMoleculeDetection" => {
                    if attr(&attrs, "IsImage") == Some("true") {
                        let dom = self.capture_rest(name, attrs)?;
                        let node = flim_node(&dom, path).map_err(|detail| self.fault(detail))?;
                        if found.is_some() {
                            return Err(self.fault("the LIF data holds more than one image"));
                        }
                        found = Some(node);
                    } else {
                        self.skip_rest(&name)?;
                    }
                }
                Ev::End => return Ok(found),
                Ev::Eof => return Err(self.fault("the XML header ends inside Data")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn parse_image(&mut self, path: &str) -> Result<Option<ImageNode>, Error> {
        let mut channels: Vec<ChannelDesc> = Vec::new();
        let mut dimensions: Vec<DimensionDesc> = Vec::new();
        let mut tile_scan: Option<TileScan> = None;
        let mut hardware_atts: Vec<Node> = Vec::new();
        let mut described = false;
        loop {
            match self.next()? {
                Ev::Start(name, _) if name == "ImageDescription" => {
                    described = true;
                    self.parse_description(&mut channels, &mut dimensions)?;
                }
                Ev::Start(name, attrs) if name == "Attachment" => match attr(&attrs, "Name") {
                    Some("TileScanInfo") => {
                        tile_scan = Some(self.parse_tile_scan(&attrs)?);
                    }
                    Some("HardwareSetting" | "HardwareSettingList") => {
                        let dom = self.capture_rest(name, attrs)?;
                        hardware_atts.push(dom);
                    }
                    _ => self.skip_rest(&name)?,
                },
                Ev::End => break,
                Ev::Eof => return Err(self.fault("the XML header ends inside an image")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
        if described && (channels.is_empty() || dimensions.is_empty()) {
            return Err(self.fault("the LIF image description holds no channels or no dimensions"));
        }
        if channels.is_empty() || dimensions.is_empty() {
            return Ok(None);
        }
        channels.sort_by_key(|channel| channel.bytes_inc);
        if channels.iter().all(|channel| channel.dye_name.is_none())
            && let Some(dyes) = hardware_dyes(&hardware_atts, channels.len())
        {
            for (channel, dye) in channels.iter_mut().zip(dyes) {
                channel.dye_name = dye;
            }
        }
        let mut hardware = Hardware::default();
        if let Some(att) = hardware_atts.iter().find(|att| {
            matches!(
                att.attr("Name"),
                Some("HardwareSetting" | "HardwareSettingList")
            )
        }) {
            hardware.acquisition_mode = acquisition_mode(att);
        }
        if let Some(att) = hardware_atts
            .iter()
            .find(|att| att.attr("Name") == Some("HardwareSetting"))
        {
            hardware.lambda_windows = lambda_windows(att).map_err(|detail| self.fault(detail))?;
        }
        Ok(Some(ImageNode {
            path: path.to_string(),
            memory_block_id: String::new(),
            channels,
            dimensions,
            hardware,
            tile_scan: tile_scan.filter(|scan| !scan.tiles.is_empty()),
            flim: None,
            external: None,
        }))
    }

    fn parse_description(
        &mut self,
        channels: &mut Vec<ChannelDesc>,
        dimensions: &mut Vec<DimensionDesc>,
    ) -> Result<(), Error> {
        loop {
            match self.next()? {
                Ev::Start(name, _) if name == "Channels" => self.parse_channels(channels)?,
                Ev::Start(name, _) if name == "Dimensions" => self.parse_dimensions(dimensions)?,
                Ev::End => return Ok(()),
                Ev::Eof => return Err(self.fault("the XML header ends inside a description")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn parse_channels(&mut self, channels: &mut Vec<ChannelDesc>) -> Result<(), Error> {
        loop {
            match self.next()? {
                Ev::Start(name, attrs) if name == "ChannelDescription" => {
                    channels.push(self.parse_channel(&attrs)?);
                }
                Ev::Empty(name, attrs) if name == "ChannelDescription" => {
                    channels.push(channel_of(&attrs, None).map_err(|detail| self.fault(detail))?);
                }
                Ev::End => return Ok(()),
                Ev::Eof => return Err(self.fault("the XML header ends inside channels")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn parse_channel(&mut self, attrs: &Attrs) -> Result<ChannelDesc, Error> {
        let mut dye_name: Option<String> = None;
        loop {
            match self.next()? {
                Ev::Start(name, _) if name == "ChannelProperty" => {
                    let dom = self.capture_rest(name, Vec::new())?;
                    if dye_name.is_none()
                        && child_text(&dom, "Key") == Some("DyeName")
                        && let Some(value) = child_text(&dom, "Value")
                    {
                        dye_name = dye(value);
                    }
                }
                Ev::End => {
                    return channel_of(attrs, dye_name).map_err(|detail| self.fault(detail));
                }
                Ev::Eof => return Err(self.fault("the XML header ends inside a channel")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn parse_dimensions(&mut self, dimensions: &mut Vec<DimensionDesc>) -> Result<(), Error> {
        loop {
            match self.next()? {
                Ev::Start(name, attrs) if name == "DimensionDescription" => {
                    dimensions.push(dimension_of(&attrs).map_err(|detail| self.fault(detail))?);
                    self.skip_rest(&name)?;
                }
                Ev::Empty(name, attrs) if name == "DimensionDescription" => {
                    dimensions.push(dimension_of(&attrs).map_err(|detail| self.fault(detail))?);
                }
                Ev::End => return Ok(()),
                Ev::Eof => return Err(self.fault("the XML header ends inside dimensions")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }

    fn parse_tile_scan(&mut self, attrs: &Attrs) -> Result<TileScan, Error> {
        let flag = |key: &str| attr(attrs, key).is_some_and(|value| value.trim() == "1");
        let mut scan = TileScan {
            flip_x: flag("FlipX"),
            flip_y: flag("FlipY"),
            swap_xy: flag("SwapXY"),
            tiles: Vec::new(),
        };
        loop {
            match self.next()? {
                Ev::Start(name, attrs) if name == "Tile" => {
                    scan.tiles
                        .push(tile_of(&attrs).map_err(|detail| self.fault(detail))?);
                    self.skip_rest(&name)?;
                }
                Ev::Empty(name, attrs) if name == "Tile" => {
                    scan.tiles
                        .push(tile_of(&attrs).map_err(|detail| self.fault(detail))?);
                }
                Ev::End => return Ok(scan),
                Ev::Eof => return Err(self.fault("the XML header ends inside a tile scan")),
                Ev::Start(name, _) => self.skip_rest(&name)?,
                _ => {}
            }
        }
    }
}

fn local_name(start: &BytesStart) -> String {
    String::from_utf8_lossy(start.name().local_name().as_ref()).into_owned()
}

fn attributes(start: &BytesStart, path: &Path) -> Result<Attrs, Error> {
    let mut out = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| {
            crate::error::Error::metadata(crate::error::Format::Lif, path, error.to_string())
        })?;
        let key = String::from_utf8_lossy(attribute.key.local_name().as_ref()).into_owned();
        let value = attribute
            .normalized_value(Default::default())
            .map_err(|error| {
                crate::error::Error::metadata(crate::error::Format::Lif, path, error.to_string())
            })?
            .into_owned();
        out.push((key, value));
    }
    Ok(out)
}

fn dimension_of(attrs: &Attrs) -> Result<DimensionDesc, String> {
    let dim_id = attr_u32(attrs, "DimID")?
        .ok_or_else(|| "the LIF dimension holds no `DimID` attribute".to_string())?;
    let count = attr_u32(attrs, "NumberOfElements")?
        .ok_or_else(|| "the LIF dimension holds no `NumberOfElements` attribute".to_string())?;
    Ok(DimensionDesc {
        axis: Axis::from_dim_id(dim_id),
        count,
        origin: attr_f64(attrs, "Origin")?.unwrap_or(0.0),
        length: attr_f64(attrs, "Length")?.unwrap_or(0.0),
        unit: attr(attrs, "Unit").unwrap_or("").to_string(),
        bytes_inc: attr_u64(attrs, "BytesInc")?
            .ok_or_else(|| "the LIF dimension holds no `BytesInc` attribute".to_string())?,
    })
}

fn tile_of(attrs: &Attrs) -> Result<TilePosition, String> {
    Ok(TilePosition {
        field_x: attr_i64(attrs, "FieldX")?,
        field_y: attr_i64(attrs, "FieldY")?,
        pos_x: attr_f64(attrs, "PosX")?,
        pos_y: attr_f64(attrs, "PosY")?,
    })
}

fn channel_of(attrs: &Attrs, dye_name: Option<String>) -> Result<ChannelDesc, String> {
    Ok(ChannelDesc {
        data_type: attr_u32(attrs, "DataType")?
            .ok_or_else(|| "the LIF channel holds no `DataType` attribute".to_string())?,
        resolution_bits: attr_u32(attrs, "Resolution")?
            .ok_or_else(|| "the LIF channel holds no `Resolution` attribute".to_string())?,
        bytes_inc: attr_u64(attrs, "BytesInc")?
            .ok_or_else(|| "the LIF channel holds no `BytesInc` attribute".to_string())?,
        lut_name: attr(attrs, "LUTName").unwrap_or("").to_string(),
        dye_name,
        channel_tag: attr_u32(attrs, "ChannelTag")?.unwrap_or(0),
    })
}

fn dye(value: &str) -> Option<String> {
    let value = value.trim();
    let value = value.strip_prefix("Leica/").unwrap_or(value).trim();
    (!value.is_empty() && value != "None").then(|| value.to_string())
}

#[derive(Clone, Debug)]
struct Node {
    name: String,
    attrs: Attrs,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        attr(&self.attrs, name)
    }

    fn children_named<'a>(&'a self, name: &str) -> Vec<&'a Node> {
        self.children
            .iter()
            .filter(|child| child.name == name)
            .collect()
    }

    fn descendants<'a>(&'a self, out: &mut Vec<&'a Node>) {
        for child in &self.children {
            out.push(child);
            child.descendants(out);
        }
    }
}

fn child_text<'a>(node: &'a Node, tag: &str) -> Option<&'a str> {
    node.children_named(tag)
        .first()
        .map(|child| child.text.trim())
}

fn acquisition_mode(att: &Node) -> Option<String> {
    let mut all = Vec::new();
    att.descendants(&mut all);
    let mut camera = false;
    for node in all {
        if node.name == "ATLConfocalSettingDefinition"
            || (node.name == "ScannerSettingRecord"
                && node.attr("Identifier") == Some("dblPinhole"))
        {
            return Some("Laser Scanning Confocal".to_string());
        }
        camera |= node.name == "ATLCameraSettingDefinition";
    }
    camera.then(|| "Widefield".to_string())
}

fn lambda_windows(att: &Node) -> Result<Option<LambdaWindows>, String> {
    let mut all = Vec::new();
    att.descendants(&mut all);
    let Some(node) = all.iter().find(|node| {
        node.name == "LambdaEmission" && node.attr("ValidLambdaDetectionDefinition") != Some("0")
    }) else {
        return Ok(None);
    };
    let windows = LambdaWindows {
        begin_nm: attr_f64(&node.attrs, "LambdaDetectionBegin")?.ok_or_else(|| {
            "the LIF lambda definition holds no `LambdaDetectionBegin` attribute".to_string()
        })?,
        step_nm: attr_f64(&node.attrs, "LambdaDetectionStepSize")?.ok_or_else(|| {
            "the LIF lambda definition holds no `LambdaDetectionStepSize` attribute".to_string()
        })?,
        bandwidth_nm: attr_f64(&node.attrs, "LambdaDetectionBandWidth")?.ok_or_else(|| {
            "the LIF lambda definition holds no `LambdaDetectionBandWidth` attribute".to_string()
        })?,
        step_count: attr_u32(&node.attrs, "LambdaDetectionStepCount")?.ok_or_else(|| {
            "the LIF lambda definition holds no `LambdaDetectionStepCount` attribute".to_string()
        })?,
    };
    if !(windows.begin_nm.is_finite()
        && windows.begin_nm > 0.0
        && windows.step_nm.is_finite()
        && windows.bandwidth_nm.is_finite()
        && windows.bandwidth_nm > 0.0)
    {
        return Err("the LIF lambda definition holds values outside its valid range".to_string());
    }
    Ok(Some(windows))
}

fn hardware_dyes(atts: &[Node], count: usize) -> Option<Vec<Option<String>>> {
    let mut hs: Option<&Node> = None;
    for att in atts {
        match att.attr("Name") {
            Some("HardwareSetting") => {
                hs = Some(att);
                break;
            }
            Some("HardwareSettingList") => {
                let mut settings = att.children_named("HardwareSetting").into_iter();
                hs = settings.next().filter(|_| settings.next().is_none());
                break;
            }
            _ => {}
        }
    }
    let hs = hs?;
    let is_setting = |node: &Node| node.name == "ATLConfocalSettingDefinition";
    let sequential = hs.children_named("LDM_Block_Sequential").into_iter().next();
    let mut steps: Vec<&Node> = sequential
        .and_then(|node| {
            node.children_named("LDM_Block_Sequential_List")
                .into_iter()
                .next()
        })
        .map(|list| {
            list.children
                .iter()
                .filter(|child| is_setting(child))
                .collect()
        })
        .unwrap_or_default();
    if steps.is_empty() {
        let main = hs
            .children
            .iter()
            .find(|child| is_setting(child))
            .or_else(|| {
                sequential
                    .and_then(|node| {
                        node.children_named("LDM_Block_Sequential_Master")
                            .into_iter()
                            .next()
                    })?
                    .children
                    .iter()
                    .find(|child| is_setting(child))
            })?;
        steps.push(main);
    }
    let mut dyes: Vec<Option<String>> = Vec::new();
    for step in &steps {
        let bands: Vec<&Node> = step
            .children_named("Spectro")
            .iter()
            .flat_map(|spectro| spectro.children_named("MultiBand"))
            .collect();
        if bands.is_empty() {
            return None;
        }
        let detectors: Vec<&Node> = step
            .children_named("DetectorList")
            .iter()
            .flat_map(|list| list.children_named("Detector"))
            .filter(|detector| detector.attr("IsActive") == Some("1"))
            .collect();
        for detector in detectors {
            let channel = detector.attr("Channel");
            match bands.iter().find(|band| band.attr("Channel") == channel) {
                Some(band) => dyes.push(band.attr("DyeName").and_then(dye)),
                None if channel == Some("100") => dyes.push(None),
                None => return None,
            }
            if dyes.len() > count {
                return None;
            }
        }
    }
    let named: Vec<&String> = dyes.iter().flatten().collect();
    let distinct = named
        .iter()
        .enumerate()
        .all(|(index, held)| !named[..index].contains(held));
    (dyes.len() == count && !named.is_empty() && distinct).then_some(dyes)
}

fn flim_node(smd: &Node, path: &str) -> Result<ImageNode, String> {
    let raw = smd
        .children_named("Dataset")
        .into_iter()
        .next()
        .and_then(|dataset| dataset.children_named("RawData").into_iter().next());
    let mut dims = Vec::new();
    if let Some(dimensions) =
        raw.and_then(|raw| raw.children_named("Dimensions").into_iter().next())
    {
        for dim in dimensions.children_named("Dimension") {
            let id = child_text(dim, "DimensionIdentifier")
                .ok_or_else(|| "the LIF FLIM dimension holds no identifier".to_string())?
                .to_string();
            let text = child_text(dim, "Size")
                .ok_or_else(|| "the LIF FLIM dimension holds no size".to_string())?;
            let size: u32 = text.parse().map_err(|error| {
                format!("the LIF FLIM dimension size `{text}` is invalid: {error}")
            })?;
            dims.push((id, size));
        }
    }
    Ok(ImageNode {
        path: path.to_string(),
        memory_block_id: String::new(),
        channels: Vec::new(),
        dimensions: Vec::new(),
        hardware: Hardware::default(),
        tile_scan: None,
        flim: Some(Flim { dims }),
        external: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(pairs: &[(&str, &str)]) -> Attrs {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn channel_attributes_are_required() {
        let full = attrs(&[("DataType", "0"), ("Resolution", "16"), ("BytesInc", "2")]);
        let channel = channel_of(&full, None).expect("a complete channel");
        assert_eq!(channel.resolution_bits, 16);
        for missing in ["DataType", "Resolution", "BytesInc"] {
            let partial: Attrs = full
                .iter()
                .filter(|(key, _)| key != missing)
                .cloned()
                .collect();
            assert!(
                channel_of(&partial, None).is_err(),
                "a channel without {missing} is rejected"
            );
        }
    }
}
