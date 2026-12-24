use std::path::Path;

use grana_warp::Warp;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::bdv::Error;

#[derive(Clone, Debug, PartialEq)]
pub struct Affine {
    pub matrix: [[f64; 3]; 3],
    pub offset: [f64; 3],
}

impl Affine {
    pub fn identity() -> Self {
        Self {
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            offset: [0.0; 3],
        }
    }

    pub fn apply(&self, point: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|row| {
            self.matrix[row][0] * point[0]
                + self.matrix[row][1] * point[1]
                + self.matrix[row][2] * point[2]
                + self.offset[row]
        })
    }

    pub fn compose(&self, inner: &Affine) -> Affine {
        Affine {
            matrix: [0, 1, 2].map(|row| {
                [0, 1, 2].map(|column| {
                    self.matrix[row][0] * inner.matrix[0][column]
                        + self.matrix[row][1] * inner.matrix[1][column]
                        + self.matrix[row][2] * inner.matrix[2][column]
                })
            }),
            offset: self.apply(inner.offset),
        }
    }

    pub fn inverted(&self) -> Option<Affine> {
        let m = &self.matrix;
        let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let inv_det = 1.0 / det;
        let matrix = [
            [
                (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * inv_det,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * inv_det,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * inv_det,
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * inv_det,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * inv_det,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * inv_det,
            ],
            [
                (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * inv_det,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * inv_det,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * inv_det,
            ],
        ];
        let offset = [0, 1, 2].map(|row| {
            -(matrix[row][0] * self.offset[0]
                + matrix[row][1] * self.offset[1]
                + matrix[row][2] * self.offset[2])
        });
        if matrix
            .iter()
            .flatten()
            .chain(&offset)
            .all(|v| v.is_finite())
        {
            Some(Affine { matrix, offset })
        } else {
            None
        }
    }

    pub fn to_warp(&self) -> Option<Warp> {
        let matrix = self.matrix.map(|row| row.map(|v| v as f32));
        let offset = self.offset.map(|v| v as f32);
        if matrix
            .iter()
            .flatten()
            .chain(&offset)
            .all(|v| v.is_finite())
        {
            Some(Warp::affine(matrix, offset))
        } else {
            None
        }
    }
}

pub fn unit_to_um(unit: Option<&str>) -> f64 {
    match unit
        .unwrap_or("micrometer")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "nm" | "nanometer" | "nanometers" | "nanometre" | "nanometres" => 1.0e-3,
        "mm" | "millimeter" | "millimeters" => 1.0e3,
        "m" | "meter" | "meters" => 1.0e6,
        "cm" => 1.0e4,
        _ => 1.0,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub id: u32,
    pub name: Option<String>,
    pub voxel: Option<[f64; 3]>,
    pub unit: Option<String>,
    pub channel: Option<u32>,
}

impl Setup {
    pub fn channel_id(&self) -> u32 {
        self.channel.unwrap_or(0)
    }

    pub fn voxel_um(&self) -> [f64; 3] {
        let scale = unit_to_um(self.unit.as_deref());
        self.voxel
            .unwrap_or([1.0, 1.0, 1.0])
            .map(|value| value * scale)
    }
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub id: u32,
    pub name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Registration {
    pub timepoint: u32,
    pub setup: u32,
    pub transforms: Vec<Affine>,
}

impl Registration {
    pub fn composed(&self) -> Affine {
        let mut composed = Affine::identity();
        for transform in &self.transforms {
            composed = composed.compose(transform);
        }
        composed
    }

    pub fn gather_um(&self, scale: f64, voxel_um: [f64; 3]) -> Option<Warp> {
        let model_inverse = self.composed().inverted()?;
        let to_world_index = Affine {
            matrix: [
                [1.0 / scale, 0.0, 0.0],
                [0.0, 1.0 / scale, 0.0],
                [0.0, 0.0, 1.0 / scale],
            ],
            offset: [0.0; 3],
        };
        let to_source_um = Affine {
            matrix: [
                [voxel_um[0], 0.0, 0.0],
                [0.0, voxel_um[1], 0.0],
                [0.0, 0.0, voxel_um[2]],
            ],
            offset: [0.5 * voxel_um[0], 0.5 * voxel_um[1], 0.5 * voxel_um[2]],
        };
        to_source_um
            .compose(&model_inverse)
            .compose(&to_world_index)
            .to_warp()
    }

    pub fn local_warp(
        &self,
        reference: &Affine,
        ref_voxel_um: [f64; 3],
        level_origin: [f32; 3],
        level_spacing: [f32; 3],
    ) -> Option<Warp> {
        let model_inverse = self.composed().inverted()?;
        let to_ref_index = Affine {
            matrix: [
                [1.0 / ref_voxel_um[0], 0.0, 0.0],
                [0.0, 1.0 / ref_voxel_um[1], 0.0],
                [0.0, 0.0, 1.0 / ref_voxel_um[2]],
            ],
            offset: [0, 1, 2].map(|axis| -f64::from(level_origin[axis]) / ref_voxel_um[axis] - 0.5),
        };
        let index_map = model_inverse.compose(reference).compose(&to_ref_index);
        let mut matrix = [[0.0f64; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                matrix[row][column] = f64::from(level_spacing[row]) * index_map.matrix[row][column];
            }
        }
        let offset = [0, 1, 2].map(|row| {
            f64::from(level_origin[row])
                + f64::from(level_spacing[row]) * (index_map.offset[row] + 0.5)
        });
        Affine { matrix, offset }.to_warp()
    }
}

#[derive(Clone, Debug)]
pub struct SpimData {
    pub base: String,
    pub hdf5: String,
    pub setups: Vec<Setup>,
    pub channels: Vec<Channel>,
    pub timepoints: Vec<u32>,
    pub registrations: Vec<Registration>,
    pub missing: Vec<(u32, u32)>,
}

impl SpimData {
    pub fn channel_name(&self, id: u32) -> Option<&str> {
        self.channels
            .iter()
            .find(|channel| channel.id == id)
            .and_then(|channel| channel.name.as_deref())
    }

    pub fn is_missing(&self, timepoint: u32, setup: u32) -> bool {
        self.missing.contains(&(timepoint, setup))
    }
}

struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.name == name)
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_str())
    }

    fn text(&self) -> String {
        self.text.trim().to_string()
    }
}

pub fn parse(path: &Path) -> Result<SpimData, Error> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Bdv, path, error.to_string())
    })?;
    let root = tree(path, &text)?;
    if root.name != "SpimData" {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the root element is `{}`, not `SpimData`", root.name),
        ));
    }
    let base = root
        .child("BasePath")
        .map(|child| child.text())
        .filter(|held| !held.is_empty())
        .unwrap_or_else(|| ".".to_string());
    let sequence = root.child("SequenceDescription").ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the dataset carries no sequence description",
        )
    })?;
    let loader = sequence.child("ImageLoader").ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the sequence description names no image loader",
        )
    })?;
    let format = loader.attribute("format").unwrap_or_default();
    if format != "bdv.hdf5" {
        return Err(crate::error::Error::unsupported(
            crate::error::Format::Bdv,
            path,
            format!("the image loader format `{format}` is not `bdv.hdf5`"),
        ));
    }
    let hdf5 = loader
        .child("hdf5")
        .ok_or_else(|| {
            crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                "the HDF5 image loader names no file",
            )
        })?
        .text();
    if hdf5.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the HDF5 image loader names an empty file",
        ));
    }
    let setups = setups(path, sequence)?;
    let channels = channels(path, sequence)?;
    let timepoints = timepoints(path, sequence)?;
    let registrations = registrations(path, &root)?;
    let missing = missing_views(path, sequence)?;
    Ok(SpimData {
        base,
        hdf5,
        setups,
        channels,
        timepoints,
        registrations,
        missing,
    })
}

fn missing_views(path: &Path, sequence: &Node) -> Result<Vec<(u32, u32)>, Error> {
    let mut held = Vec::new();
    if let Some(group) = sequence.child("MissingViews") {
        for node in group
            .children
            .iter()
            .filter(|child| child.name == "MissingView")
        {
            let timepoint = attribute::<u32>(path, node, "timepoint")?;
            let setup = attribute::<u32>(path, node, "setup")?;
            if !held.contains(&(timepoint, setup)) {
                held.push((timepoint, setup));
            }
        }
    }
    Ok(held)
}

fn channels(path: &Path, sequence: &Node) -> Result<Vec<Channel>, Error> {
    fn collect<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
        if node.name == "Channel" {
            out.push(node);
        }
        for child in &node.children {
            collect(child, out);
        }
    }
    let mut nodes = Vec::new();
    collect(sequence, &mut nodes);
    let mut channels = Vec::with_capacity(nodes.len());
    for node in nodes {
        let id = number::<u32>(path, node, "id")?;
        let name = node
            .child("name")
            .map(|child| child.text())
            .filter(|held| !held.is_empty());
        if channels.iter().any(|held: &Channel| held.id == id) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the channel {id} is listed twice"),
            ));
        }
        channels.push(Channel { id, name });
    }
    channels.sort_by_key(|held| held.id);
    Ok(channels)
}

fn tree(path: &Path, text: &str) -> Result<Node, Error> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    loop {
        match reader.read_event().map_err(|error| {
            crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the XML cannot be read: {error}"),
            )
        })? {
            Event::Start(event) => {
                let name = String::from_utf8_lossy(event.name().as_ref()).into_owned();
                let mut attributes = Vec::new();
                for attribute in event.attributes() {
                    let attribute = attribute.map_err(|error| {
                        crate::error::Error::metadata(
                            crate::error::Format::Bdv,
                            path,
                            format!("an attribute cannot be read: {error}"),
                        )
                    })?;
                    attributes.push((
                        String::from_utf8_lossy(attribute.key.as_ref()).into_owned(),
                        String::from_utf8_lossy(attribute.value.as_ref()).into_owned(),
                    ));
                }
                stack.push(Node {
                    name,
                    attributes,
                    children: Vec::new(),
                    text: String::new(),
                });
            }
            Event::Empty(event) => {
                let name = String::from_utf8_lossy(event.name().as_ref()).into_owned();
                let mut attributes = Vec::new();
                for attribute in event.attributes() {
                    let attribute = attribute.map_err(|error| {
                        crate::error::Error::metadata(
                            crate::error::Format::Bdv,
                            path,
                            format!("an attribute cannot be read: {error}"),
                        )
                    })?;
                    attributes.push((
                        String::from_utf8_lossy(attribute.key.as_ref()).into_owned(),
                        String::from_utf8_lossy(attribute.value.as_ref()).into_owned(),
                    ));
                }
                let node = Node {
                    name,
                    attributes,
                    children: Vec::new(),
                    text: String::new(),
                };
                finish(&mut stack, &mut root, node);
            }
            Event::Text(event) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&String::from_utf8_lossy(event.as_ref()));
                }
            }
            Event::End(_) => {
                let node = stack.pop().ok_or_else(|| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        "the XML closes an element that never opened",
                    )
                })?;
                finish(&mut stack, &mut root, node);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the XML leaves an element unclosed",
        ));
    }
    root.ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the XML carries no root element",
        )
    })
}

fn finish(stack: &mut [Node], root: &mut Option<Node>, node: Node) {
    match stack.last_mut() {
        Some(top) => top.children.push(node),
        None => *root = Some(node),
    }
}

fn setups(path: &Path, sequence: &Node) -> Result<Vec<Setup>, Error> {
    let group = sequence.child("ViewSetups").ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the sequence description lists no view setups",
        )
    })?;
    let mut setups = Vec::new();
    for node in group
        .children
        .iter()
        .filter(|child| child.name == "ViewSetup")
    {
        let id = number::<u32>(path, node, "id")?;
        let name = node
            .child("name")
            .map(|child| child.text())
            .filter(|held| !held.is_empty());
        let (voxel, unit) = match node.child("voxelSize") {
            Some(voxel) => (
                Some(triple(
                    path,
                    voxel.child("size").ok_or_else(|| {
                        crate::error::Error::metadata(
                            crate::error::Format::Bdv,
                            path,
                            format!("the view setup {id} names no voxel size"),
                        )
                    })?,
                )?),
                voxel
                    .child("unit")
                    .map(|child| child.text())
                    .filter(|held| !held.is_empty()),
            ),
            None => (None, None),
        };
        let channel = channel_of(node);
        if let Some(held) = voxel
            && held.iter().any(|value| !value.is_finite() || *value <= 0.0)
        {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the view setup {id} names a voxel size outside the physical range"),
            ));
        }
        if setups.iter().any(|held: &Setup| held.id == id) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the view setup {id} is listed twice"),
            ));
        }
        setups.push(Setup {
            id,
            name,
            voxel,
            unit,
            channel,
        });
    }
    if setups.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the sequence description lists no view setup",
        ));
    }
    setups.sort_by_key(|held| held.id);
    Ok(setups)
}

fn channel_of(setup: &Node) -> Option<u32> {
    let text = setup
        .child("attributes")
        .and_then(|attributes| attributes.child("channel"))
        .or_else(|| setup.child("channel"))
        .map(|child| child.text())?;
    text.trim().parse().ok()
}

fn timepoints(path: &Path, sequence: &Node) -> Result<Vec<u32>, Error> {
    let node = sequence.child("Timepoints").ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the sequence description lists no timepoints",
        )
    })?;
    let kind = node.attribute("type").unwrap_or_default();
    let mut points = match kind {
        "range" => {
            let first = number::<u32>(path, node, "first")?;
            let last = number::<u32>(path, node, "last")?;
            if first > last {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Bdv,
                    path,
                    format!("the timepoint range {first}..{last} is backwards"),
                ));
            }
            (first..=last).collect::<Vec<_>>()
        }
        "list" => {
            let mut held = Vec::new();
            for child in node
                .children
                .iter()
                .filter(|child| child.name == "Timepoint")
            {
                held.push(number::<u32>(path, child, "id")?);
            }
            held
        }
        "pattern" => {
            let pattern = node
                .child("integerpattern")
                .ok_or_else(|| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        "the timepoint pattern names no pattern",
                    )
                })?
                .text();
            pattern_points(path, &pattern)?
        }
        other => {
            return Err(crate::error::Error::unsupported(
                crate::error::Format::Bdv,
                path,
                format!("the timepoints type `{other}` is not range, list or pattern"),
            ));
        }
    };
    points.sort_unstable();
    points.dedup();
    if points.is_empty() {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            "the timepoints list is empty",
        ));
    }
    Ok(points)
}

fn pattern_points(path: &Path, pattern: &str) -> Result<Vec<u32>, Error> {
    let mut held = Vec::new();
    for part in pattern.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the timepoint pattern `{pattern}` carries an empty entry"),
            ));
        }
        let (span, step) = match part.split_once(':') {
            Some((span, step)) => {
                let step: u32 = step.trim().parse().map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!("the timepoint pattern `{pattern}` names a bad step"),
                    )
                })?;
                (span, step)
            }
            None => (part, 1),
        };
        if step == 0 {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the timepoint pattern `{pattern}` steps by zero"),
            ));
        }
        match span.split_once('-') {
            Some((first, last)) => {
                let first: u32 = first.trim().parse().map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!("the timepoint pattern `{pattern}` names a bad start"),
                    )
                })?;
                let last: u32 = last.trim().parse().map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!("the timepoint pattern `{pattern}` names a bad end"),
                    )
                })?;
                if first > last {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!("the timepoint pattern `{pattern}` runs backwards"),
                    ));
                }
                let mut at = first;
                loop {
                    held.push(at);
                    match at.checked_add(step) {
                        Some(next) if next <= last => at = next,
                        _ => break,
                    }
                }
            }
            None => {
                let at: u32 = span.trim().parse().map_err(|_| {
                    crate::error::Error::metadata(
                        crate::error::Format::Bdv,
                        path,
                        format!("the timepoint pattern `{pattern}` names a bad timepoint"),
                    )
                })?;
                held.push(at);
            }
        }
    }
    Ok(held)
}

fn registrations(path: &Path, root: &Node) -> Result<Vec<Registration>, Error> {
    let Some(group) = root.child("ViewRegistrations") else {
        return Ok(Vec::new());
    };
    let mut held = Vec::new();
    for node in group
        .children
        .iter()
        .filter(|child| child.name == "ViewRegistration")
    {
        let timepoint = attribute::<u32>(path, node, "timepoint")?;
        let setup = attribute::<u32>(path, node, "setup")?;
        let mut transforms = Vec::new();
        for transform in node
            .children
            .iter()
            .filter(|child| child.name == "ViewTransform")
        {
            let kind = transform.attribute("type").unwrap_or_default();
            if kind != "affine" {
                return Err(crate::error::Error::unsupported(
                    crate::error::Format::Bdv,
                    path,
                    format!("the view transform type `{kind}` is not affine"),
                ));
            }
            let affine = transform.child("affine").ok_or_else(|| {
                crate::error::Error::metadata(
                    crate::error::Format::Bdv,
                    path,
                    "an affine view transform names no matrix",
                )
            })?;
            let values = numbers(path, &affine.text())?;
            if values.len() != 12 {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Bdv,
                    path,
                    format!(
                        "an affine view transform holds {} numbers, not twelve",
                        values.len()
                    ),
                ));
            }
            transforms.push(Affine {
                matrix: [
                    [values[0], values[1], values[2]],
                    [values[4], values[5], values[6]],
                    [values[8], values[9], values[10]],
                ],
                offset: [values[3], values[7], values[11]],
            });
        }
        if held.iter().any(|registered: &Registration| {
            registered.timepoint == timepoint && registered.setup == setup
        }) {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the view at timepoint {timepoint} setup {setup} is registered twice"),
            ));
        }
        held.push(Registration {
            timepoint,
            setup,
            transforms,
        });
    }
    Ok(held)
}

fn number<T>(path: &Path, node: &Node, name: &str) -> Result<T, Error>
where
    T: std::str::FromStr,
{
    let child = node.child(name).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the `{name}` entry is missing"),
        )
    })?;
    child.text().parse::<T>().map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the `{name}` entry `{}` is not a number", child.text()),
        )
    })
}

fn attribute<T>(path: &Path, node: &Node, name: &str) -> Result<T, Error>
where
    T: std::str::FromStr,
{
    let value = node.attribute(name).ok_or_else(|| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the `{name}` attribute is missing"),
        )
    })?;
    value.trim().parse::<T>().map_err(|_| {
        crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the `{name}` attribute `{value}` is not a number"),
        )
    })
}

fn triple(path: &Path, node: &Node) -> Result<[f64; 3], Error> {
    let values = numbers(path, &node.text())?;
    if values.len() != 3 {
        return Err(crate::error::Error::metadata(
            crate::error::Format::Bdv,
            path,
            format!("the voxel size holds {} numbers, not three", values.len()),
        ));
    }
    Ok([values[0], values[1], values[2]])
}

fn numbers(path: &Path, text: &str) -> Result<Vec<f64>, Error> {
    let mut held = Vec::new();
    for part in text.split_whitespace() {
        let value: f64 = part.parse().map_err(|_| {
            crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the number `{part}` cannot be read"),
            )
        })?;
        if !value.is_finite() {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Bdv,
                path,
                format!("the number `{part}` is not finite"),
            ));
        }
        held.push(value);
    }
    Ok(held)
}
