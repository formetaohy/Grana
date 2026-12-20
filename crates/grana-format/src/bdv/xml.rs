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

    pub fn physical(&self, voxel: [f64; 3], reference: [f64; 3]) -> Affine {
        let inward = Affine {
            matrix: [
                [1.0 / voxel[0], 0.0, 0.0],
                [0.0, 1.0 / voxel[1], 0.0],
                [0.0, 0.0, 1.0 / voxel[2]],
            ],
            offset: [-0.5, -0.5, -0.5],
        };
        let outward = Affine {
            matrix: [
                [reference[0], 0.0, 0.0],
                [0.0, reference[1], 0.0],
                [0.0, 0.0, reference[2]],
            ],
            offset: [0.5 * reference[0], 0.5 * reference[1], 0.5 * reference[2]],
        };
        outward.compose(&self.composed().compose(&inward))
    }

    pub fn warp(&self, voxel: [f64; 3], reference: [f64; 3]) -> Option<Warp> {
        let physical = self.physical(voxel, reference);
        let matrix = physical.matrix.map(|row| row.map(|value| value as f32));
        let offset = physical.offset.map(|value| value as f32);
        if matrix.iter().flatten().any(|value| !value.is_finite())
            || offset.iter().any(|value| !value.is_finite())
        {
            return None;
        }
        Warp::affine(matrix, offset).inverted()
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
}

impl SpimData {
    pub fn channel_name(&self, id: u32) -> Option<&str> {
        self.channels
            .iter()
            .find(|channel| channel.id == id)
            .and_then(|channel| channel.name.as_deref())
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
    Ok(SpimData {
        base,
        hdf5,
        setups,
        channels,
        timepoints,
        registrations,
    })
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
