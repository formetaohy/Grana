use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use hdf5_pure::{AttrValue, Dataset, Datatype, DatatypeByteOrder, File};

use crate::ims::error::Error;

const CONTENT: [&str; 2] = ["Scene8/Content", "Scene/Content"];
type Link = ([u32; 2], [u32; 2]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Surfaces,
    Spots,
    Filaments,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    name: String,
    detail: String,
}

impl Diagnostic {
    pub fn new(name: &str, detail: &str) -> Self {
        assert!(!name.trim().is_empty(), "a diagnostic names its object");
        assert!(!detail.trim().is_empty(), "a diagnostic names its reason");
        Self {
            name: name.to_string(),
            detail: detail.to_string(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    mean: f32,
    minimum: f32,
    maximum: f32,
    deviation: f32,
    sum: f64,
}

impl Sample {
    pub fn new(mean: f64, minimum: f64, maximum: f64, deviation: f64, sum: f64) -> Option<Self> {
        let ordered = [mean, minimum, maximum, deviation]
            .iter()
            .all(|value| value.is_finite())
            && minimum <= mean
            && mean <= maximum
            && deviation >= 0.0
            && sum.is_finite()
            && sum >= 0.0;
        ordered.then_some(Self {
            mean: mean as f32,
            minimum: minimum as f32,
            maximum: maximum as f32,
            deviation: deviation as f32,
            sum,
        })
    }

    pub fn mean(self) -> f32 {
        self.mean
    }

    pub fn minimum(self) -> f32 {
        self.minimum
    }

    pub fn maximum(self) -> f32 {
        self.maximum
    }

    pub fn deviation(self) -> f32 {
        self.deviation
    }

    pub fn sum(self) -> f64 {
        self.sum
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    id: Option<i64>,
    vertices: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    intensities: Option<Vec<Sample>>,
}

impl Surface {
    pub fn new(
        vertices: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
        triangles: Vec<[u32; 3]>,
        intensities: Vec<Sample>,
    ) -> Self {
        assert_eq!(
            vertices.len(),
            normals.len(),
            "every surface vertex carries a normal"
        );
        Self {
            id: None,
            vertices,
            normals,
            triangles,
            intensities: Some(intensities),
        }
    }

    pub fn id(&self) -> Option<i64> {
        self.id
    }

    pub fn vertices(&self) -> &[[f32; 3]] {
        &self.vertices
    }

    pub fn normals(&self) -> &[[f32; 3]] {
        &self.normals
    }

    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    pub fn intensities(&self) -> Option<&[Sample]> {
        self.intensities.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    id: Option<i64>,
    center: [f32; 3],
    radius: f32,
    intensities: Option<Vec<Sample>>,
}

impl Spot {
    pub fn id(&self) -> Option<i64> {
        self.id
    }

    pub fn center(&self) -> [f32; 3] {
        self.center
    }

    pub fn radius(&self) -> f32 {
        self.radius
    }

    pub fn intensities(&self) -> Option<&[Sample]> {
        self.intensities.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filament {
    id: Option<i64>,
    positions: Vec<[f32; 3]>,
    radii: Vec<f32>,
    edges: Vec<[u32; 2]>,
    intensities: Option<Vec<Sample>>,
}

impl Filament {
    pub fn id(&self) -> Option<i64> {
        self.id
    }

    pub fn positions(&self) -> &[[f32; 3]] {
        &self.positions
    }

    pub fn radii(&self) -> &[f32] {
        &self.radii
    }

    pub fn edges(&self) -> &[[u32; 2]] {
        &self.edges
    }

    pub fn intensities(&self) -> Option<&[Sample]> {
        self.intensities.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Surfaces(Vec<Surface>),
    Spots(Vec<Spot>),
    Filaments(Vec<Filament>),
}

impl Frame {
    pub fn measured(&self, channels: usize) -> bool {
        let complete =
            |samples: Option<&[Sample]>| samples.is_some_and(|samples| samples.len() == channels);
        match self {
            Self::Surfaces(items) => items.iter().all(|item| complete(item.intensities())),
            Self::Spots(items) => items.iter().all(|item| complete(item.intensities())),
            Self::Filaments(items) => items.iter().all(|item| complete(item.intensities())),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    name: String,
    kind: Kind,
    frames: Vec<(u32, Frame)>,
    links: Vec<Link>,
}

impl Object {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn frames(&self) -> &[(u32, Frame)] {
        &self.frames
    }

    pub fn links(&self) -> &[Link] {
        &self.links
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    center: [f32; 3],
    objects: Vec<Object>,
    diagnostics: Vec<Diagnostic>,
}

impl Imported {
    pub fn center(&self) -> [f32; 3] {
        self.center
    }

    pub fn objects(&self) -> &[Object] {
        &self.objects
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

pub fn imported(path: &Path) -> Result<Imported, Error> {
    let file = File::open(path).map_err(|error| {
        crate::error::Error::open(crate::error::Format::Ims, path, error.to_string())
    })?;
    let center = center(&file, path)?;
    let (statistics, mut diagnostics) = statistics(&file, path);
    let candidates = content(&file, path)?;
    let mut objects = Vec::new();
    for candidate in &candidates {
        let label = candidate.label(&file);
        match read(
            &file,
            path,
            candidate,
            statistics.get(&candidate.key),
            center,
        ) {
            Ok(Some(import)) => {
                for detail in &import.failures {
                    diagnostics.push(Diagnostic::new(&label, detail));
                }
                objects.push(import.object);
            }
            Ok(None) => diagnostics.push(Diagnostic::new(
                &label,
                "the object holds no readable geometry",
            )),
            Err(detail) => diagnostics.push(Diagnostic::new(&label, &detail)),
        }
    }
    objects.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(Imported {
        center,
        objects,
        diagnostics,
    })
}

struct Import {
    object: Object,
    failures: Vec<String>,
}

#[derive(Default)]
struct Loss {
    rows: usize,
    edges: usize,
    repaired: usize,
}

impl Loss {
    fn notes(&self, kind: &str) -> Vec<String> {
        let mut notes = Vec::new();
        if self.rows > 0 {
            notes.push(format!(
                "{kind} holds {} unreadable rows that are not imported",
                self.rows
            ));
        }
        if self.edges > 0 {
            notes.push(format!(
                "{kind} holds {} edges that name no held vertex pair and are not imported",
                self.edges
            ));
        }
        if self.repaired > 0 {
            notes.push(format!(
                "{kind} holds {} invalid radii; a median radius is substituted",
                self.repaired
            ));
        }
        notes
    }
}

fn read(
    file: &File,
    path: &Path,
    candidate: &Group,
    statistics: Option<&Statistics>,
    center: [f32; 3],
) -> Result<Option<Import>, String> {
    let Some(source) = geometry(file, path, candidate)? else {
        return Ok(None);
    };
    let kind = source.kind();
    let ids = identifiers(file, candidate, kind)?;
    let (frames, loss, label) = match &source {
        Source::Surfaces(dir) => {
            let mut normal_table = None;
            for group in &candidate.paths {
                if let Some(table) = normals(file, path, group)? {
                    normal_table = Some(table);
                    break;
                }
            }
            let (frames, loss) = surfaces(file, path, dir, normal_table, center)
                .map_err(|error| error.to_string())?;
            (frames, loss, "the surface object")
        }
        Source::Graphs(dir) => {
            let (frames, loss) = graphs(file, path, dir, center)?;
            (frames, loss, "the graph object")
        }
        Source::Filaments(dir) => {
            let (frames, loss) = filaments(file, dir, center)?;
            (frames, loss, "the filament object")
        }
        Source::Spots(dir) => {
            let (frames, loss) =
                spots(file, path, dir, center).map_err(|error| error.to_string())?;
            (frames, loss, "the spot table")
        }
        Source::Points(dir) => {
            let (frames, loss) = points(file, dir, center)?;
            (frames, loss, "the point table")
        }
    };
    let frames = attach(frames, statistics, ids.as_deref());
    let mut failures = loss.notes(label);
    if frames.is_empty() {
        return Err(match failures.is_empty() {
            true => "the object holds no frame with geometry".to_string(),
            false => format!(
                "the object holds no frame with geometry: {}",
                failures.join("; ")
            ),
        });
    }
    let links = match links(file, path, candidate, &frames) {
        Ok(links) => links,
        Err(detail) => {
            failures.push(format!(
                "the object is imported without its tracks: {detail}"
            ));
            Vec::new()
        }
    };
    Ok(Some(Import {
        object: Object {
            name: candidate.label(file),
            kind,
            frames,
            links,
        },
        failures,
    }))
}

fn links(
    file: &File,
    path: &Path,
    candidate: &Group,
    frames: &[(u32, Frame)],
) -> Result<Vec<Link>, String> {
    let mut slots = BTreeMap::new();
    for (time, frame) in frames {
        for (index, id) in frame_ids(frame).into_iter().enumerate() {
            if let Some(id) = id {
                slots.insert(id, [*time, index as u32]);
            }
        }
    }
    if slots.is_empty() {
        return Ok(Vec::new());
    }
    let mut pairs = Vec::new();
    for group in &candidate.paths {
        let vertices = format!("{group}/GraphTracks/GraphVertex");
        if let Some(table) = table_if_present(file, path, &vertices, 4)? {
            for row in 0..table.rows {
                let values = table.row(row);
                let (Some(source), Some(target)) = (id_of(values[0]), id_of(values[2])) else {
                    return Err(
                        "the Imaris track vertex table holds a non-integer object id".to_string(),
                    );
                };
                pairs.push([source, target]);
            }
            continue;
        }
        let edges = format!("{group}/TrackEdge0");
        let Some(records) = records_if_present(file, &edges)? else {
            continue;
        };
        let (Some(first), Some(second)) = (
            column(&records, "ID_ObjectA"),
            column(&records, "ID_ObjectB"),
        ) else {
            return Err(format!(
                "the Imaris track edge table `{edges}` names no linked objects"
            ));
        };
        for (first, second) in first.iter().zip(&second) {
            let (Some(first), Some(second)) = (id_of(*first), id_of(*second)) else {
                return Err("the Imaris track edge table holds a non-integer object id".to_string());
            };
            pairs.push([first, second]);
        }
    }
    let mut linked = Vec::new();
    let mut dropped = 0usize;
    for [source, target] in pairs {
        match (slots.get(&source), slots.get(&target)) {
            (Some(first), Some(second)) => linked.push((*first, *second)),
            _ => dropped += 1,
        }
    }
    if dropped > 0 {
        return Err(format!("{dropped} track edges name no imported object"));
    }
    Ok(linked)
}

fn table_if_present(
    file: &File,
    path: &Path,
    dataset: &str,
    columns: usize,
) -> Result<Option<Table>, String> {
    match file.dataset(dataset) {
        Ok(_) => read_table(file, path, dataset, columns)
            .map(Some)
            .map_err(|error| error.to_string()),
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => Ok(None),
        Err(error) => Err(format!(
            "the Imaris dataset `{dataset}` cannot be opened: {error}"
        )),
    }
}

fn records_if_present(file: &File, dataset: &str) -> Result<Option<Records>, String> {
    read_records(file, dataset)
        .map_err(|error| format!("the Imaris track edge table `{dataset}` cannot be read: {error}"))
}

fn frame_ids(frame: &Frame) -> Vec<Option<i64>> {
    match frame {
        Frame::Surfaces(surfaces) => surfaces.iter().map(Surface::id).collect(),
        Frame::Spots(spots) => spots.iter().map(Spot::id).collect(),
        Frame::Filaments(filaments) => filaments.iter().map(Filament::id).collect(),
    }
}

fn center(file: &File, path: &Path) -> Result<[f32; 3], Error> {
    let group = match file.group("DataSetInfo/Image") {
        Ok(group) => group,
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok([0.0; 3]);
        }
        Err(error) => {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris image info cannot be opened: {error}"),
            ));
        }
    };
    let attrs = group.attrs().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("the Imaris image info cannot be read: {error}"),
        )
    })?;
    let mut center = [0.0f32; 3];
    for (axis, slot) in center.iter_mut().enumerate() {
        let bound = |key: String| -> Result<Option<f64>, Error> {
            match attrs.get(&key) {
                None => Ok(None),
                Some(attribute) => value(attribute)
                    .map_err(|detail| {
                        crate::error::Error::metadata(
                            crate::error::Format::Ims,
                            path,
                            format!("the Imaris extent bound: {detail}"),
                        )
                    })?
                    .map(Some)
                    .ok_or_else(|| {
                        crate::error::Error::metadata(
                            crate::error::Format::Ims,
                            path,
                            format!("the Imaris attribute `{key}` holds no number"),
                        )
                    }),
            }
        };
        let low = bound(format!("ExtMin{axis}"))?;
        let high = bound(format!("ExtMax{axis}"))?;
        match (low, high) {
            (Some(minimum), Some(maximum)) => {
                if !minimum.is_finite() || !maximum.is_finite() {
                    return Err(crate::error::Error::metadata(
                        crate::error::Format::Ims,
                        path,
                        format!("the Imaris extent on axis {axis} is not finite"),
                    ));
                }
                *slot = (0.5 * (minimum + maximum)) as f32;
            }
            (None, None) => {}
            _ => {
                return Err(crate::error::Error::metadata(
                    crate::error::Format::Ims,
                    path,
                    format!("the Imaris extent declares only one bound on axis {axis}"),
                ));
            }
        }
    }
    Ok(center)
}

fn text(attribute: &AttrValue) -> Option<String> {
    let joined = |parts: &[String]| parts.concat().trim_end_matches('\0').trim().to_string();
    let value = match attribute {
        AttrValue::String(value)
        | AttrValue::AsciiString(value)
        | AttrValue::VarLenString(value)
        | AttrValue::VarLenAsciiString(value) => value.trim().to_string(),
        AttrValue::StringSized { value, .. } | AttrValue::AsciiStringSized { value, .. } => {
            value.trim().to_string()
        }
        AttrValue::StringArray(parts)
        | AttrValue::AsciiStringArray(parts)
        | AttrValue::VarLenStringArray(parts)
        | AttrValue::VarLenAsciiStringArray(parts)
        | AttrValue::VarLenAsciiCharArray(parts) => joined(parts),
        AttrValue::StringArraySized { values, .. }
        | AttrValue::AsciiStringArraySized { values, .. } => joined(values),
        _ => return None,
    };
    (!value.is_empty()).then_some(value)
}

fn value(attribute: &AttrValue) -> Result<Option<f64>, String> {
    match attribute {
        AttrValue::F32(value) => Ok(Some(f64::from(*value))),
        AttrValue::F64(value) => Ok(Some(*value)),
        AttrValue::I8(value) => Ok(Some(f64::from(*value))),
        AttrValue::I16(value) => Ok(Some(f64::from(*value))),
        AttrValue::I32(value) => Ok(Some(f64::from(*value))),
        AttrValue::I64(value) => Ok(Some(*value as f64)),
        AttrValue::U8(value) => Ok(Some(f64::from(*value))),
        AttrValue::U16(value) => Ok(Some(f64::from(*value))),
        AttrValue::U32(value) => Ok(Some(f64::from(*value))),
        AttrValue::U64(value) => Ok(Some(*value as f64)),
        other => match text(other) {
            None => Ok(None),
            Some(text) => text
                .parse()
                .map(Some)
                .map_err(|error| format!("the Imaris attribute `{text}` is not a number: {error}")),
        },
    }
}

struct Group {
    key: String,
    id: Option<i64>,
    names: Vec<String>,
    paths: Vec<String>,
}

impl Group {
    fn new(key: String, id: Option<i64>, name: Option<String>, path: String) -> Self {
        Self {
            key,
            id,
            names: name.into_iter().collect(),
            paths: vec![path],
        }
    }

    fn absorb(&mut self, path: String, name: Option<String>) {
        self.paths.push(path);
        if let Some(name) = name
            && !self.names.contains(&name)
        {
            self.names.push(name);
        }
    }

    fn matches(&self, id: Option<i64>, folder: &str, name: Option<&str>) -> bool {
        match (self.id, id) {
            (Some(held), Some(other)) => held == other,
            (None, _) => {
                self.key == folder
                    || name.is_some_and(|name| self.names.iter().any(|held| held == name))
            }
            (Some(_), None) => self.key == folder,
        }
    }

    fn label(&self, file: &File) -> String {
        self.paths
            .iter()
            .find_map(|path| label(file, path))
            .or_else(|| self.names.first().cloned())
            .unwrap_or_else(|| self.key.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Surfaces(String),
    Filaments(String),
    Graphs(String),
    Spots(String),
    Points(String),
}

impl Source {
    fn kind(&self) -> Kind {
        match self {
            Self::Surfaces(_) => Kind::Surfaces,
            Self::Filaments(_) | Self::Graphs(_) => Kind::Filaments,
            Self::Spots(_) | Self::Points(_) => Kind::Spots,
        }
    }
}

fn content(file: &File, path: &Path) -> Result<Vec<Group>, Error> {
    let mut found: Vec<Group> = Vec::new();
    for root in CONTENT {
        let Ok(group) = file.group(root) else {
            continue;
        };
        let mut names = group.groups().map_err(|error| {
            crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
        })?;
        names.sort();
        for folder in names {
            let full = format!("{root}/{folder}");
            let id = identity(file, path, &full)?;
            let name = label(file, &full);
            match found
                .iter_mut()
                .find(|held| held.matches(id, &folder, name.as_deref()))
            {
                Some(held) => held.absorb(full, name),
                None => found.push(Group::new(folder, id, name, full)),
            }
        }
    }
    Ok(found)
}

fn identity(file: &File, path: &Path, group: &str) -> Result<Option<i64>, Error> {
    let held = match file.group(group) {
        Ok(held) => held,
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris group `{group}` cannot be opened: {error}"),
            ));
        }
    };
    let attrs = held.attrs().map_err(|error| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("the Imaris group `{group}` cannot be read: {error}"),
        )
    })?;
    let Some(attribute) = attrs.get("Id") else {
        return Ok(None);
    };
    let parsed = value(attribute).map_err(|detail| {
        crate::error::Error::metadata(
            crate::error::Format::Ims,
            path,
            format!("the Imaris object id: {detail}"),
        )
    })?;
    match parsed.and_then(id_of) {
        Some(id) => Ok(Some(id)),
        None => Err(crate::error::Error::metadata(
            crate::error::Format::Ims,
            path,
            "the Imaris object id is not an integer",
        )),
    }
}

fn datasets(file: &File, path: &Path, group: &str) -> Result<Vec<String>, Error> {
    file.group(group)
        .map_err(|error| {
            crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
        })?
        .datasets()
        .map_err(|error| {
            crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
        })
}

fn holds(file: &File, path: &Path, group: &str, dataset: &str) -> bool {
    datasets(file, path, group).is_ok_and(|held| held.iter().any(|name| name == dataset))
}

fn geometry(file: &File, path: &Path, candidate: &Group) -> Result<Option<Source>, String> {
    let mut blocked = None;
    for group in &candidate.paths {
        let Ok(held) = datasets(file, path, group) else {
            continue;
        };
        let holds_here = |wanted: &str| held.iter().any(|name| name == wanted);
        if ["TimeNVerticesNTriangles", "Vertices", "Triangles"]
            .iter()
            .all(|wanted| holds_here(wanted))
        {
            return Ok(Some(Source::Surfaces(group.clone())));
        }
        let surfaces = format!("{group}/Surfaces");
        if ["TimeNVerticesNTriangles", "Vertices", "Triangles"]
            .iter()
            .all(|wanted| holds(file, path, &surfaces, wanted))
        {
            return Ok(Some(Source::Surfaces(surfaces)));
        }
        if ["Vertex", "Edge", "Filament"]
            .iter()
            .all(|wanted| holds_here(wanted))
        {
            return Ok(Some(Source::Filaments(group.clone())));
        }
        let graphs = format!("{group}/Graphs");
        if ["TimesNVerticesNEdgesRoots", "Vertices", "Segments"]
            .iter()
            .all(|wanted| holds(file, path, &graphs, wanted))
        {
            return Ok(Some(Source::Graphs(graphs)));
        }
        if ["CoordsXYZR", "Time"]
            .iter()
            .all(|wanted| holds_here(wanted))
        {
            return Ok(Some(Source::Spots(group.clone())));
        }
        let points = format!("{group}/Points");
        if ["CoordsXYZR", "Time"]
            .iter()
            .all(|wanted| holds(file, path, &points, wanted))
        {
            return Ok(Some(Source::Spots(points)));
        }
        if holds_here("Vertex") && holds(file, path, &format!("{group}/Points"), "Point") {
            return Ok(Some(Source::Points(group.clone())));
        }
        if holds_here("Vertex") && holds_here("Point") {
            return Ok(Some(Source::Points(group.clone())));
        }
        if holds_here("SurfaceModel") || holds_here("BlockData") {
            blocked =
                Some("the object stores only an Imaris block model, which is not read".to_string());
        }
    }
    match blocked {
        Some(detail) => Err(detail),
        None => Ok(None),
    }
}

fn label(file: &File, group: &str) -> Option<String> {
    let attrs = file.group(group).ok()?.attrs().ok()?;
    let name = text(attrs.get("Name")?)?;
    (!name.trim().is_empty()).then(|| name.trim().to_string())
}

fn identifiers(file: &File, candidate: &Group, kind: Kind) -> Result<Option<Vec<i64>>, String> {
    let names: &[&str] = match kind {
        Kind::Surfaces => &["Surface"],
        Kind::Spots => &["Point", "Spot"],
        Kind::Filaments => &["Filament"],
    };
    for group in &candidate.paths {
        for name in names {
            for path in [
                format!("{group}/{name}"),
                format!("{group}/Surfaces/{name}"),
                format!("{group}/Points/{name}"),
            ] {
                if let Some(ids) = identifiers_at(file, &path)? {
                    return Ok(Some(ids));
                }
            }
        }
    }
    Ok(None)
}

fn identifiers_at(file: &File, dataset: &str) -> Result<Option<Vec<i64>>, String> {
    let held = match file.dataset(dataset) {
        Ok(held) => held,
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!(
                "the Imaris identifier dataset `{dataset}` cannot be opened: {error}"
            ));
        }
    };
    if let Some(records) = records(file, dataset)? {
        if let Some(ids) = column(&records, "ID") {
            let mut out = Vec::with_capacity(ids.len());
            for value in &ids {
                match id_of(*value) {
                    Some(id) => out.push(id),
                    None => {
                        return Err(format!(
                            "the Imaris identifier dataset `{dataset}` holds a non-integer id"
                        ));
                    }
                }
            }
            return Ok(Some(out));
        }
        return Ok(None);
    }
    let rows = held
        .shape()
        .ok()
        .and_then(|shape| shape.first().copied())
        .map(|value| value as usize)
        .ok_or_else(|| format!("the Imaris identifier dataset `{dataset}` declares no rows"))?;
    let raw = held.read_raw().map_err(|error| {
        format!("the Imaris identifier dataset `{dataset}` cannot be read: {error}")
    })?;
    if rows == 0 || raw.len() < rows * 8 {
        return Ok(None);
    }
    Ok(Some(
        raw.as_chunks::<8>()
            .0
            .iter()
            .take(rows)
            .map(|record| i64::from_le_bytes(*record))
            .collect(),
    ))
}

fn records(file: &File, dataset: &str) -> Result<Option<Records>, String> {
    read_records(file, dataset)
}

fn column(records: &Records, name: &str) -> Option<Vec<f64>> {
    let index = records.fields.iter().position(|field| field == name)?;
    records
        .rows
        .iter()
        .map(|row| match row.get(index)? {
            FieldValue::Number(value) => Some(*value),
            FieldValue::Text(_) => None,
        })
        .collect()
}

fn surfaces(
    file: &File,
    path: &Path,
    geometry: &str,
    normals: Option<Table>,
    center: [f32; 3],
) -> Result<(Vec<(u32, Frame)>, Loss), Error> {
    let counts = read_table(
        file,
        path,
        &format!("{geometry}/TimeNVerticesNTriangles"),
        3,
    )?;
    let vertices = read_table(file, path, &format!("{geometry}/Vertices"), 3)?;
    let triangles = read_table(file, path, &format!("{geometry}/Triangles"), 3)?;
    let mut frames: BTreeMap<u32, Vec<Surface>> = BTreeMap::new();
    let mut loss = Loss::default();
    let mut vertex_start = 0usize;
    let mut triangle_start = 0usize;
    for row in 0..counts.rows {
        let values = counts.row(row);
        let held_vertices = count_of(values[1]).map_err(|detail| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the surface counts: {detail}"),
            )
        })?;
        let held_triangles = count_of(values[2]).map_err(|detail| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the surface counts: {detail}"),
            )
        })?;
        let Some(vertex_end) = vertex_start.checked_add(held_vertices) else {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "the surface counts name more vertices than the vertex table holds",
            ));
        };
        let Some(triangle_end) = triangle_start.checked_add(held_triangles) else {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "the surface counts name more triangles than the triangle table holds",
            ));
        };
        if vertex_end > vertices.rows {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "the surface counts name more vertices than the vertex table holds",
            ));
        }
        if triangle_end > triangles.rows {
            return Err(crate::error::Error::metadata(
                crate::error::Format::Ims,
                path,
                "the surface counts name more triangles than the triangle table holds",
            ));
        }
        let positions = vertices.slab(vertex_start, vertex_end);
        let faces = triangles.slab(triangle_start, triangle_end);
        let face_list = faces_of(&faces);
        let surface = Surface {
            vertices: positions
                .iter()
                .map(|value| {
                    [
                        value[0] as f32 - center[0],
                        value[1] as f32 - center[1],
                        value[2] as f32 - center[2],
                    ]
                })
                .collect(),
            normals: normals
                .as_ref()
                .and_then(|table| unit_normals(&table.slab(vertex_start, vertex_end)))
                .unwrap_or_else(|| computed_normals(&positions, &faces)),
            triangles: face_list.clone().unwrap_or_default(),
            id: None,
            intensities: None,
        };
        if face_list.is_some()
            && !surface.vertices.is_empty()
            && !surface.triangles.is_empty()
            && surface
                .vertices
                .iter()
                .flatten()
                .all(|value| value.is_finite())
        {
            let time = time_of(values[0]).map_err(|detail| {
                crate::error::Error::read(
                    crate::error::Format::Ims,
                    path,
                    format!("the surface counts: {detail}"),
                )
            })?;
            frames.entry(time).or_default().push(surface);
        } else {
            loss.rows += 1;
        }
        vertex_start = vertex_end;
        triangle_start = triangle_end;
    }
    Ok((
        frames
            .into_iter()
            .map(|(time, surfaces)| (time, Frame::Surfaces(surfaces)))
            .collect(),
        loss,
    ))
}

fn normals(file: &File, path: &Path, group: &str) -> Result<Option<Table>, String> {
    for candidate in [format!("{group}/Vertex"), format!("{group}/Normals")] {
        match file.dataset(&candidate) {
            Ok(_) => {
                return read_table(file, path, &candidate, 3)
                    .map(Some)
                    .map_err(|error| error.to_string());
            }
            Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {}
            Err(error) => {
                return Err(format!(
                    "the Imaris normals dataset `{candidate}` cannot be opened: {error}"
                ));
            }
        }
    }
    Ok(None)
}

fn unit_normals(values: &[Vec<f64>]) -> Option<Vec<[f32; 3]>> {
    values
        .iter()
        .map(|value| {
            let length = (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt();
            (length > 1.0e-6 && value.iter().all(|part| part.is_finite())).then(|| {
                [
                    (value[0] / length) as f32,
                    (value[1] / length) as f32,
                    (value[2] / length) as f32,
                ]
            })
        })
        .collect()
}

fn computed_normals(vertices: &[Vec<f64>], triangles: &[Vec<f64>]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; vertices.len()];
    for triangle in triangles {
        let [a, b, c] = [0, 1, 2].map(|slot| triangle[slot].max(0.0) as usize);
        if a >= vertices.len() || b >= vertices.len() || c >= vertices.len() {
            continue;
        }
        let point = |index: usize| {
            [
                vertices[index][0] as f32,
                vertices[index][1] as f32,
                vertices[index][2] as f32,
            ]
        };
        let (first, second, third) = (point(a), point(b), point(c));
        let edge = [
            second[0] - first[0],
            second[1] - first[1],
            second[2] - first[2],
        ];
        let other = [
            third[0] - first[0],
            third[1] - first[1],
            third[2] - first[2],
        ];
        let normal = [
            edge[1] * other[2] - edge[2] * other[1],
            edge[2] * other[0] - edge[0] * other[2],
            edge[0] * other[1] - edge[1] * other[0],
        ];
        for index in [a, b, c] {
            for (axis, value) in normal.iter().enumerate() {
                normals[index][axis] += value;
            }
        }
    }
    for normal in &mut normals {
        let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        if length > 1.0e-6 {
            for value in normal.iter_mut() {
                *value /= length;
            }
        }
    }
    normals
}

fn spots(
    file: &File,
    path: &Path,
    geometry: &str,
    center: [f32; 3],
) -> Result<(Vec<(u32, Frame)>, Loss), Error> {
    let coords = read_table(file, path, &format!("{geometry}/CoordsXYZR"), 4)?;
    let times = read_table(file, path, &format!("{geometry}/Time"), 1)?;
    if times.rows != coords.rows {
        return Err(crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            "the Imaris spot table holds a different number of times than coordinates",
        ));
    }
    let radii = table_if_present(file, path, &format!("{geometry}/RadiusYZ"), 2)
        .map_err(|detail| crate::error::Error::read(crate::error::Format::Ims, path, detail))?;
    if let Some(table) = &radii
        && table.rows != coords.rows
    {
        return Err(crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            "the Imaris spot table holds a different number of radii than coordinates",
        ));
    }
    let mut frames: BTreeMap<u32, Vec<Spot>> = BTreeMap::new();
    let mut loss = Loss::default();
    for row in 0..coords.rows {
        let values = coords.row(row);
        let radius = match radii.as_ref() {
            Some(table) => (values[3].abs() + table.row(row)[1].abs()) * 0.5,
            None => values[3].abs(),
        };
        if !values[..3].iter().all(|value| value.is_finite())
            || !radius.is_finite()
            || radius <= 0.0
        {
            loss.rows += 1;
            continue;
        }
        let time = time_of(times.row(row)[0]).map_err(|detail| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the spot times: {detail}"),
            )
        })?;
        frames.entry(time).or_default().push(Spot {
            center: [
                values[0] as f32 - center[0],
                values[1] as f32 - center[1],
                values[2] as f32 - center[2],
            ],
            radius: radius as f32,
            id: None,
            intensities: None,
        });
    }
    Ok((
        frames
            .into_iter()
            .map(|(time, spots)| (time, Frame::Spots(spots)))
            .collect(),
        loss,
    ))
}

fn graphs(
    file: &File,
    path: &Path,
    directory: &str,
    center: [f32; 3],
) -> Result<(Vec<(u32, Frame)>, Loss), String> {
    let counts = table(
        file,
        path,
        &format!("{directory}/TimesNVerticesNEdgesRoots"),
        4,
    )?;
    let vertices = table(file, path, &format!("{directory}/Vertices"), 5)?;
    let segments = table(file, path, &format!("{directory}/Segments"), 2)?;
    let mut order = (0..counts.rows).collect::<Vec<_>>();
    order.sort_by(|left, right| counts.row(*left)[0].total_cmp(&counts.row(*right)[0]));
    let mut frames: BTreeMap<u32, Vec<Filament>> = BTreeMap::new();
    let mut loss = Loss::default();
    let mut vertex_start = 0usize;
    let mut edge_start = 0usize;
    for row in order {
        let values = counts.row(row);
        let held_vertices = count_of(values[1])?;
        let held_edges = count_of(values[2])?;
        let Some(vertex_end) = vertex_start.checked_add(held_vertices) else {
            return Err(
                "the graph counts name more vertices than the vertex table holds".to_string(),
            );
        };
        let Some(edge_end) = edge_start.checked_add(held_edges) else {
            return Err(
                "the graph counts name more edges than the segment table holds".to_string(),
            );
        };
        if vertex_end > vertices.rows {
            return Err(
                "the graph counts name more vertices than the vertex table holds".to_string(),
            );
        }
        if edge_end > segments.rows {
            return Err(
                "the graph counts name more edges than the segment table holds".to_string(),
            );
        }
        let (filament, graph_loss) = graph(
            &vertices,
            vertex_start..vertex_end,
            &segments,
            edge_start..edge_end,
            center,
        );
        loss.edges += graph_loss.edges;
        loss.repaired += graph_loss.repaired;
        if let Some(filament) = filament {
            frames
                .entry(time_of(values[0])?)
                .or_default()
                .push(filament);
        } else {
            loss.rows += 1;
        }
        vertex_start = vertex_end;
        edge_start = edge_end;
    }
    Ok((
        frames
            .into_iter()
            .map(|(time, filaments)| (time, Frame::Filaments(filaments)))
            .collect(),
        loss,
    ))
}

fn graph(
    vertices: &Table,
    nodes: std::ops::Range<usize>,
    segments: &Table,
    edges: std::ops::Range<usize>,
    center: [f32; 3],
) -> (Option<Filament>, Loss) {
    let mut loss = Loss::default();
    if nodes.len() < 2 || edges.is_empty() {
        loss.edges += edges.len();
        return (None, loss);
    }
    let positions = nodes
        .clone()
        .map(|index| {
            let value = vertices.row(index);
            [
                value[0] as f32 - center[0],
                value[1] as f32 - center[1],
                value[2] as f32 - center[2],
            ]
        })
        .collect::<Vec<_>>();
    let radii = nodes
        .clone()
        .map(|index| (0.5 * vertices.row(index)[3].abs()) as f32)
        .collect::<Vec<_>>();
    let mut held = Vec::with_capacity(edges.len());
    for index in edges {
        let value = segments.row(index);
        let (Ok(a), Ok(b)) = (count_of(value[0]), count_of(value[1])) else {
            loss.edges += 1;
            continue;
        };
        if !(nodes.contains(&a) && nodes.contains(&b)) || a == b {
            loss.edges += 1;
            continue;
        }
        held.push([(a - nodes.start) as u32, (b - nodes.start) as u32]);
    }
    if held.is_empty() {
        return (None, loss);
    }
    let (radii, repaired) = positive(radii, &positions);
    let Some(radii) = radii else {
        return (None, loss);
    };
    let built = build(positions, radii, held);
    if built.is_some() {
        loss.repaired += repaired;
    }
    (built, loss)
}

fn filaments(
    file: &File,
    group: &str,
    center: [f32; 3],
) -> Result<(Vec<(u32, Frame)>, Loss), String> {
    let vertices = records(file, &format!("{group}/Vertex"))?
        .ok_or_else(|| "the filament object holds no vertex records".to_string())?;
    let edges = records(file, &format!("{group}/Edge"))?
        .ok_or_else(|| "the filament object holds no edge records".to_string())?;
    let filaments = records(file, &format!("{group}/Filament"))?
        .ok_or_else(|| "the filament object holds no filament records".to_string())?;
    let positions = coordinates(&vertices, center)
        .ok_or_else(|| "the filament vertices do not hold finite positions".to_string())?;
    let radii = column(&vertices, "Radius")
        .ok_or_else(|| "the filament vertices hold no radius".to_string())?;
    let first = column(&edges, "VertexA")
        .ok_or_else(|| "the filament edges hold no first vertex".to_string())?;
    let second = column(&edges, "VertexB")
        .ok_or_else(|| "the filament edges hold no second vertex".to_string())?;
    let times = column(&filaments, "ID_Time")
        .ok_or_else(|| "the filaments hold no frame index".to_string())?;
    let node_begin = column(&filaments, "IndexVertexBegin")
        .ok_or_else(|| "the filaments hold no vertex range".to_string())?;
    let node_end = column(&filaments, "IndexVertexEnd")
        .ok_or_else(|| "the filaments hold no vertex range".to_string())?;
    let edge_begin = column(&filaments, "IndexEdgeBegin")
        .ok_or_else(|| "the filaments hold no edge range".to_string())?;
    let edge_end = column(&filaments, "IndexEdgeEnd")
        .ok_or_else(|| "the filaments hold no edge range".to_string())?;
    let mut frames: BTreeMap<u32, Vec<Filament>> = BTreeMap::new();
    let mut loss = Loss::default();
    for row in 0..filaments.rows.len() {
        let nodes = range(node_begin[row], node_end[row], positions.len());
        let held = range(edge_begin[row], edge_end[row], first.len());
        let (Some(nodes), Some(held)) = (nodes, held) else {
            loss.rows += 1;
            continue;
        };
        if nodes.is_empty() || held.is_empty() {
            loss.rows += 1;
            continue;
        }
        let slice = positions[nodes.clone()].to_vec();
        let slice_radii = radii[nodes.clone()]
            .iter()
            .map(|radius| *radius as f32)
            .collect::<Vec<_>>();
        let mut links = Vec::new();
        for edge in held {
            let (Ok(a), Ok(b)) = (count_of(first[edge]), count_of(second[edge])) else {
                loss.edges += 1;
                continue;
            };
            if !(nodes.contains(&a) && nodes.contains(&b)) || a == b {
                loss.edges += 1;
                continue;
            }
            links.push([(a - nodes.start) as u32, (b - nodes.start) as u32]);
        }
        if links.is_empty() {
            loss.rows += 1;
            continue;
        }
        let (radii, repaired) = positive(slice_radii, &slice);
        let Some(radii) = radii else {
            loss.rows += 1;
            continue;
        };
        if let Some(filament) = build(slice, radii, links) {
            loss.repaired += repaired;
            frames
                .entry(time_of(times[row])?)
                .or_default()
                .push(filament);
        } else {
            loss.rows += 1;
        }
    }
    Ok((
        frames
            .into_iter()
            .map(|(time, filaments)| (time, Frame::Filaments(filaments)))
            .collect(),
        loss,
    ))
}

fn points(file: &File, group: &str, center: [f32; 3]) -> Result<(Vec<(u32, Frame)>, Loss), String> {
    let vertices = records(file, &format!("{group}/Vertex"))?
        .ok_or_else(|| "the spot object holds no vertex records".to_string())?;
    let points = match records(file, &format!("{group}/Points/Point"))? {
        Some(held) => held,
        None => records(file, &format!("{group}/Point"))?
            .ok_or_else(|| "the spot object holds no point records".to_string())?,
    };
    let positions = coordinates(&vertices, center)
        .ok_or_else(|| "the spot vertices do not hold finite positions".to_string())?;
    let radii = column(&vertices, "Radius")
        .ok_or_else(|| "the spot vertices hold no radius".to_string())?;
    let nodes = column(&points, "IndexVertex")
        .ok_or_else(|| "the spot points name no vertex".to_string())?;
    let times = column(&points, "ID_Time")
        .ok_or_else(|| "the spot points hold no frame index".to_string())?;
    let mut frames: BTreeMap<u32, Vec<Spot>> = BTreeMap::new();
    let mut loss = Loss::default();
    for row in 0..points.rows.len() {
        let node = count_of(nodes[row]).ok();
        let radius = node.and_then(|index| radii.get(index).copied());
        let center = node.and_then(|index| positions.get(index).copied());
        let (Some(center), Some(radius)) = (center, radius) else {
            loss.rows += 1;
            continue;
        };
        let radius = radius.abs();
        if !center.iter().all(|value| value.is_finite()) || !radius.is_finite() || radius <= 0.0 {
            loss.rows += 1;
            continue;
        }
        frames.entry(time_of(times[row])?).or_default().push(Spot {
            center,
            radius: radius as f32,
            id: None,
            intensities: None,
        });
    }
    Ok((
        frames
            .into_iter()
            .map(|(time, spots)| (time, Frame::Spots(spots)))
            .collect(),
        loss,
    ))
}

fn coordinates(records: &Records, center: [f32; 3]) -> Option<Vec<[f32; 3]>> {
    let x = column(records, "PositionX")?;
    let y = column(records, "PositionY")?;
    let z = column(records, "PositionZ")?;
    x.iter()
        .zip(y.iter())
        .zip(z.iter())
        .map(|((x, y), z)| {
            let point = [
                *x as f32 - center[0],
                *y as f32 - center[1],
                *z as f32 - center[2],
            ];
            point.iter().all(|value| value.is_finite()).then_some(point)
        })
        .collect()
}

fn build(positions: Vec<[f32; 3]>, radii: Vec<f32>, edges: Vec<[u32; 2]>) -> Option<Filament> {
    if positions.len() < 2 || radii.len() != positions.len() || edges.is_empty() {
        return None;
    }
    if !positions.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let count = positions.len() as u32;
    let mut kept = Vec::with_capacity(edges.len());
    for edge in edges {
        if edge[0] >= count || edge[1] >= count || edge[0] == edge[1] {
            continue;
        }
        kept.push(edge);
    }
    if kept.is_empty() {
        return None;
    }
    Some(Filament {
        positions,
        radii,
        edges: kept,
        id: None,
        intensities: None,
    })
}

fn positive(radii: Vec<f32>, positions: &[[f32; 3]]) -> (Option<Vec<f32>>, usize) {
    let valid = |radius: &f32| radius.is_finite() && *radius > 0.0;
    let invalid = radii.iter().filter(|radius| !valid(radius)).count();
    let fallback = if radii.iter().all(valid) {
        0.0
    } else {
        let mut sorted = radii
            .iter()
            .copied()
            .filter(|radius| valid(radius))
            .collect::<Vec<_>>();
        sorted.sort_by(f32::total_cmp);
        let Some(fallback) = sorted
            .get(sorted.len() / 2)
            .copied()
            .or_else(|| nearest(positions))
        else {
            return (None, 0);
        };
        fallback
    };
    let held = radii
        .iter()
        .map(|radius| {
            let value = if valid(radius) { *radius } else { fallback };
            (value > 0.0).then_some(value)
        })
        .collect::<Option<Vec<f32>>>();
    let repaired = if held.is_some() { invalid } else { 0 };
    (held, repaired)
}

fn nearest(positions: &[[f32; 3]]) -> Option<f32> {
    let mut nearest = f32::INFINITY;
    for pair in positions.windows(2) {
        let distance = ((pair[1][0] - pair[0][0]).powi(2)
            + (pair[1][1] - pair[0][1]).powi(2)
            + (pair[1][2] - pair[0][2]).powi(2))
        .sqrt();
        if distance.is_finite() && distance > 0.0 {
            nearest = nearest.min(distance);
        }
    }
    nearest.is_finite().then_some(0.5 * nearest)
}

fn range(begin: f64, end: f64, limit: usize) -> Option<std::ops::Range<usize>> {
    let begin = count_of(begin).ok()?;
    let end = count_of(end).ok()?.min(limit);
    (begin < end && begin < limit).then_some(begin..end)
}

fn table(file: &File, path: &Path, dataset: &str, columns: usize) -> Result<Table, String> {
    read_table(file, path, dataset, columns).map_err(|error| error.to_string())
}

struct Table {
    rows: usize,
    columns: usize,
    values: Vec<f64>,
}

impl Table {
    fn row(&self, index: usize) -> &[f64] {
        let start = index * self.columns;
        &self.values[start..start + self.columns]
    }

    fn slab(&self, start: usize, end: usize) -> Vec<Vec<f64>> {
        (start..end.min(self.rows))
            .map(|index| self.row(index).to_vec())
            .collect()
    }
}

fn read_table(file: &File, path: &Path, dataset: &str, columns: usize) -> Result<Table, Error> {
    let held = file.dataset(dataset).map_err(|error| {
        crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
    })?;
    let shape = held.shape().map_err(|error| {
        crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
    })?;
    let rows = shape.first().copied().unwrap_or(0) as usize;
    let stored = shape.get(1).copied().unwrap_or(1) as usize;
    if rows == 0 || (shape.len() > 1 && stored != columns) {
        return Err(crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("the Imaris dataset `{dataset}` does not hold {columns} columns"),
        ));
    }
    let values = read_columns(&held, rows, columns, path, dataset)?;
    Ok(Table {
        rows,
        columns,
        values,
    })
}

fn read_columns(
    dataset: &Dataset,
    rows: usize,
    columns: usize,
    path: &Path,
    name: &str,
) -> Result<Vec<f64>, Error> {
    let datatype = dataset.datatype().map_err(|error| {
        crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
    })?;
    let raw = dataset.read_raw().map_err(|error| {
        crate::error::Error::read(crate::error::Format::Ims, path, error.to_string())
    })?;
    let count = rows.checked_mul(columns).ok_or_else(|| {
        crate::error::Error::read(
            crate::error::Format::Ims,
            path,
            format!("the Imaris dataset `{name}` does not hold its declared rows"),
        )
    })?;
    if let Some(width) = number_size(&datatype) {
        let needed = count.checked_mul(width).ok_or_else(|| {
            crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris dataset `{name}` does not hold its declared rows"),
            )
        })?;
        if raw.len() < needed {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris dataset `{name}` does not hold its declared rows"),
            ));
        }
        return raw
            .chunks_exact(width)
            .take(count)
            .map(|element| {
                number_decode(&datatype, element).ok_or_else(|| {
                    crate::error::Error::read(
                        crate::error::Format::Ims,
                        path,
                        format!("the Imaris dataset `{name}` holds an unreadable number"),
                    )
                })
            })
            .collect();
    }
    if let Datatype::Compound { size, ref members } = datatype {
        let fields = members
            .iter()
            .filter(|member| number_size(&member.datatype).is_some())
            .collect::<Vec<_>>();
        if fields.len() != columns {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris dataset `{name}` does not hold {columns} numeric fields"),
            ));
        }
        let record = size as usize;
        let declared = rows.checked_mul(record);
        if record == 0 || declared.is_none_or(|needed| raw.len() < needed) {
            return Err(crate::error::Error::read(
                crate::error::Format::Ims,
                path,
                format!("the Imaris dataset `{name}` does not hold its declared rows"),
            ));
        }
        let mut values = Vec::with_capacity(count);
        for index in 0..rows {
            let start = index * record;
            for field in &fields {
                let width = number_size(&field.datatype).expect("the field is numeric");
                let offset = start + field.byte_offset as usize;
                let reader = |slice: &[u8]| {
                    number_decode(&field.datatype, slice).ok_or_else(|| {
                        crate::error::Error::read(
                            crate::error::Format::Ims,
                            path,
                            format!("the Imaris dataset `{name}` holds an unreadable number"),
                        )
                    })
                };
                let slice = raw.get(offset..offset + width).ok_or_else(|| {
                    crate::error::Error::read(
                        crate::error::Format::Ims,
                        path,
                        format!("the Imaris dataset `{name}` cuts a numeric record"),
                    )
                })?;
                values.push(reader(slice)?);
            }
        }
        return Ok(values);
    }
    Err(crate::error::Error::read(
        crate::error::Format::Ims,
        path,
        format!("the Imaris dataset `{name}` is not numeric"),
    ))
}

fn time_of(value: f64) -> Result<u32, String> {
    let count = count_of(value)?;
    u32::try_from(count).map_err(|_| format!("the Imaris time {value} overflows"))
}

fn attach(
    frames: Vec<(u32, Frame)>,
    statistics: Option<&Statistics>,
    ids: Option<&[i64]>,
) -> Vec<(u32, Frame)> {
    let mut attached = Vec::with_capacity(frames.len());
    let mut global = 0usize;
    for (time, frame) in frames {
        let frame = match frame {
            Frame::Surfaces(mut surfaces) => {
                for surface in &mut surfaces {
                    surface.intensities =
                        statistics.and_then(|held| held.samples(time, global, ids));
                    surface.id = ids.and_then(|held| held.get(global).copied());
                    global += 1;
                }
                Frame::Surfaces(surfaces)
            }
            Frame::Spots(mut spots) => {
                for spot in &mut spots {
                    spot.intensities = statistics.and_then(|held| held.samples(time, global, ids));
                    spot.id = ids.and_then(|held| held.get(global).copied());
                    global += 1;
                }
                Frame::Spots(spots)
            }
            Frame::Filaments(mut filaments) => {
                for filament in &mut filaments {
                    filament.intensities =
                        statistics.and_then(|held| held.samples(time, global, ids));
                    filament.id = ids.and_then(|held| held.get(global).copied());
                    global += 1;
                }
                Frame::Filaments(filaments)
            }
        };
        attached.push((time, frame));
    }
    attached
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Metric {
    Mean,
    Minimum,
    Maximum,
    Deviation,
    Sum,
}

#[derive(Default)]
struct Intensity {
    mean: Option<f64>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    deviation: Option<f64>,
    sum: Option<f64>,
}

struct Statistics {
    channels: usize,
    values: BTreeMap<(i64, i64), Vec<Intensity>>,
}

impl Statistics {
    fn samples(&self, time: u32, index: usize, ids: Option<&[i64]>) -> Option<Vec<Sample>> {
        let id = ids
            .and_then(|held| held.get(index).copied())
            .unwrap_or(index as i64 + 1);
        let intensity = self
            .values
            .get(&(id, time as i64))
            .or_else(|| self.values.get(&(id, -1)))?;
        if intensity.len() != self.channels {
            return None;
        }
        intensity
            .iter()
            .map(|held| {
                Sample::new(
                    held.mean?,
                    held.minimum?,
                    held.maximum?,
                    held.deviation?,
                    held.sum?,
                )
            })
            .collect()
    }

    fn value(&mut self, id: i64, time: i64, channel: usize) -> &mut Intensity {
        let values = self.values.entry((id, time)).or_default();
        if values.len() <= channel {
            values.resize_with(channel + 1, Intensity::default);
        }
        &mut values[channel]
    }
}

fn statistics(file: &File, path: &Path) -> (BTreeMap<String, Statistics>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let tables = match scene_tables(file) {
        Ok(tables) => tables,
        Err(error) => {
            diagnostics.push(Diagnostic::new(
                &crate::ims::dataset_name(path),
                &format!("the Imaris statistics cannot be listed: {error}"),
            ));
            return (BTreeMap::new(), diagnostics);
        }
    };
    let mut held: BTreeMap<String, Statistics> = BTreeMap::new();
    for table in &tables {
        let (columns, failures) = metrics(table);
        for failure in failures {
            diagnostics.push(Diagnostic::new(&named(table), &failure));
        }
        if columns.is_empty() {
            continue;
        }
        let channels = columns
            .iter()
            .map(|(_, _, channel)| channel + 1)
            .max()
            .unwrap_or(0);
        let values = match read_scene_table(file, table) {
            Ok(values) => values,
            Err(error) => {
                diagnostics.push(Diagnostic::new(
                    &named(table),
                    &format!("the Imaris statistics cannot be read: {error}"),
                ));
                continue;
            }
        };
        if values.len() != table.stat_columns.len() || values.len() < 2 {
            diagnostics.push(Diagnostic::new(
                &named(table),
                "the Imaris statistics do not hold the columns they declare",
            ));
            continue;
        }
        let entry = held
            .entry(table.object.clone())
            .or_insert_with(|| Statistics {
                channels,
                values: BTreeMap::new(),
            });
        entry.channels = entry.channels.max(channels);
        let mut skipped = 0usize;
        for row in 0..values[1].len() {
            let (Some(id), Some(time)) = (id_of(values[0][row]), id_of(values[1][row])) else {
                skipped += 1;
                continue;
            };
            for (column, metric, channel) in &columns {
                let Some(value) = values.get(*column).and_then(|held| held.get(row)).copied()
                else {
                    continue;
                };
                if !value.is_finite() {
                    continue;
                }
                let slot = entry.value(id, time, *channel);
                match metric {
                    Metric::Mean => slot.mean = Some(value),
                    Metric::Minimum => slot.minimum = Some(value),
                    Metric::Maximum => slot.maximum = Some(value),
                    Metric::Deviation => slot.deviation = Some(value),
                    Metric::Sum => slot.sum = Some(value),
                }
            }
        }
        if skipped > 0 {
            diagnostics.push(Diagnostic::new(
                &named(table),
                &format!(
                    "{skipped} Imaris statistic rows hold non-integer ids or times and are not imported"
                ),
            ));
        }
    }
    (held, diagnostics)
}

fn named(table: &SceneTable) -> String {
    table
        .object_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| table.object.clone())
}

fn metrics(table: &SceneTable) -> (Vec<(usize, Metric, usize)>, Vec<String>) {
    let mut columns = Vec::new();
    let mut failures = Vec::new();
    for (index, column) in table
        .columns
        .iter()
        .enumerate()
        .take(table.stat_columns.len())
    {
        let Some(metric) = metric(&column.name) else {
            continue;
        };
        match channel(&column.name) {
            Ok(channel) => columns.push((index, metric, channel)),
            Err(detail) => failures.push(detail),
        }
    }
    (columns, failures)
}

fn metric(name: &str) -> Option<Metric> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("intensity ")?;
    if rest.starts_with("mean") {
        Some(Metric::Mean)
    } else if rest.starts_with("min") {
        Some(Metric::Minimum)
    } else if rest.starts_with("max") {
        Some(Metric::Maximum)
    } else if rest.starts_with("standard deviation") || rest.starts_with("stddev") {
        Some(Metric::Deviation)
    } else if rest.starts_with("sum") {
        Some(Metric::Sum)
    } else {
        None
    }
}

fn channel(name: &str) -> Result<usize, String> {
    match name.find("Channel=") {
        None => Ok(0),
        Some(start) => {
            let rest = &name[start + "Channel=".len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() {
                return Err(format!(
                    "the Imaris statistic `{name}` names no channel number"
                ));
            }
            digits.parse().map_err(|error| {
                format!("the Imaris statistic `{name}` channel is invalid: {error}")
            })
        }
    }
}

fn count_of(value: f64) -> Result<usize, String> {
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
        return Err(format!("the Imaris count {value} is not a whole number"));
    }
    let count = value as usize;
    if count as f64 != value {
        return Err(format!(
            "the Imaris count {value} is outside the supported range"
        ));
    }
    Ok(count)
}

fn id_of(value: f64) -> Option<i64> {
    if !value.is_finite() || value.fract() != 0.0 {
        return None;
    }
    if value < -9223372036854775808.0 || value >= 9223372036854775808.0 {
        return None;
    }
    Some(value as i64)
}

fn faces_of(faces: &[Vec<f64>]) -> Option<Vec<[u32; 3]>> {
    let mut out = Vec::with_capacity(faces.len());
    for face in faces {
        let mut triangle = [0u32; 3];
        for (slot, value) in triangle.iter_mut().zip(face.iter()) {
            let count = count_of(*value).ok()?;
            *slot = u32::try_from(count).ok()?;
        }
        out.push(triangle);
    }
    Some(out)
}

fn number_size(datatype: &Datatype) -> Option<usize> {
    match datatype {
        Datatype::FloatingPoint { size, .. } | Datatype::FixedPoint { size, .. } => {
            Some(*size as usize)
        }
        _ => None,
    }
}

fn number_decode(datatype: &Datatype, bytes: &[u8]) -> Option<f64> {
    if bytes.len() > 8 {
        return None;
    }
    let big = matches!(
        datatype,
        Datatype::FloatingPoint {
            byte_order: DatatypeByteOrder::BigEndian,
            ..
        } | Datatype::FixedPoint {
            byte_order: DatatypeByteOrder::BigEndian,
            ..
        }
    );
    let mut buffer = [0u8; 8];
    if big {
        for (slot, byte) in bytes.iter().rev().enumerate() {
            buffer[slot] = *byte;
        }
    } else {
        buffer[..bytes.len()].copy_from_slice(bytes);
    }
    match datatype {
        Datatype::FloatingPoint { size: 8, .. } => Some(f64::from_le_bytes(buffer)),
        Datatype::FloatingPoint { size: 4, .. } => {
            Some(f64::from(f32::from_le_bytes(buffer[..4].try_into().ok()?)))
        }
        Datatype::FixedPoint { size, layout, .. } => {
            if !(1..=8).contains(size) {
                return None;
            }
            let value = u64::from_le_bytes(buffer);
            if layout.signed {
                let shift = 64 - 8 * *size;
                Some(((value << shift) as i64 >> shift) as f64)
            } else {
                Some(value as f64)
            }
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum FieldValue {
    Number(f64),
    Text(String),
}

impl FieldValue {
    fn number(&self) -> Option<f64> {
        match self {
            FieldValue::Number(value) => Some(*value),
            FieldValue::Text(_) => None,
        }
    }

    fn text(&self) -> String {
        match self {
            FieldValue::Number(value) => format!("{value}"),
            FieldValue::Text(value) => value.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Records {
    fields: Vec<String>,
    text: Vec<bool>,
    rows: Vec<Vec<FieldValue>>,
}

impl Records {
    fn col(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|field| field == name)
    }
}

const MAX_RECORD_BYTES: u64 = 512 << 20;

type FieldDecoder = (bool, usize, Box<dyn Fn(&[u8]) -> FieldValue>);

type RecordDecoder = (usize, usize, Box<dyn Fn(&[u8]) -> FieldValue>);

fn field_decoder(datatype: &Datatype) -> Option<FieldDecoder> {
    match datatype {
        Datatype::FixedPoint { size, .. } if matches!(size, 1 | 2 | 4 | 8) => {
            let held = datatype.clone();
            Some((
                false,
                *size as usize,
                Box::new(move |bytes: &[u8]| {
                    FieldValue::Number(number_decode(&held, bytes).unwrap_or(f64::NAN))
                }),
            ))
        }
        Datatype::FloatingPoint { size, .. } if matches!(size, 4 | 8) => {
            let held = datatype.clone();
            Some((
                false,
                *size as usize,
                Box::new(move |bytes: &[u8]| {
                    FieldValue::Number(number_decode(&held, bytes).unwrap_or(f64::NAN))
                }),
            ))
        }
        Datatype::String { size, .. } => Some((
            true,
            *size as usize,
            Box::new(|bytes: &[u8]| {
                FieldValue::Text(
                    String::from_utf8_lossy(until_nul(bytes))
                        .trim_end()
                        .to_string(),
                )
            }),
        )),
        _ => None,
    }
}

fn until_nul(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    &bytes[..end]
}

fn read_records(file: &File, path: &str) -> Result<Option<Records>, String> {
    let dataset = match file.dataset(path) {
        Ok(dataset) => dataset,
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!(
                "the Imaris dataset `{path}` cannot be opened: {error}"
            ));
        }
    };
    let members = match dataset.datatype() {
        Ok(Datatype::Compound { size, members }) => (size, members),
        _ => return Ok(None),
    };
    let (elem_size, members) = members;
    let shape = dataset
        .shape()
        .map_err(|error| format!("the Imaris dataset `{path}` cannot be read: {error}"))?;
    if shape.len() != 1 {
        return Ok(None);
    }
    let rows = shape[0];
    let elem = u64::from(elem_size);
    if rows.saturating_mul(elem) > MAX_RECORD_BYTES {
        return Err(format!(
            "the Imaris dataset `{path}` holds {rows} records of {elem} bytes"
        ));
    }
    let mut decoders: Vec<RecordDecoder> = Vec::new();
    let mut out = Records::default();
    for member in &members {
        if let Some((text, width, decode)) = field_decoder(&member.datatype) {
            let offset = usize::try_from(member.byte_offset).unwrap_or(usize::MAX);
            if offset.saturating_add(width) <= elem_size as usize {
                out.fields.push(member.name.clone());
                out.text.push(text);
                decoders.push((offset, width, decode));
            }
        }
    }
    if decoders.is_empty() {
        return Ok(None);
    }
    let raw = if rows == 0 {
        Vec::new()
    } else {
        dataset
            .read_raw()
            .map_err(|error| format!("the Imaris dataset `{path}` cannot be read: {error}"))?
    };
    let elem = elem as usize;
    if raw.len() < (rows as usize).saturating_mul(elem) {
        return Err(format!(
            "the Imaris dataset `{path}` holds {} bytes for {rows} records of {elem}",
            raw.len()
        ));
    }
    out.rows = raw
        .chunks_exact(elem)
        .take(rows as usize)
        .map(|record| {
            decoders
                .iter()
                .map(|(offset, width, decode)| decode(&record[*offset..*offset + *width]))
                .collect()
        })
        .collect();
    Ok(Some(out))
}

#[derive(Clone, Debug, PartialEq)]
enum StatColumn {
    Id,
    Time,
    Factor(String, Option<Vec<String>>),
    Statistic(Vec<i64>),
}

struct SceneTable {
    object: String,
    object_name: Option<String>,
    category: i64,
    stat_columns: Vec<StatColumn>,
    columns: Vec<ColumnInfo>,
}

struct ColumnInfo {
    name: String,
}

#[derive(Clone, Debug)]
struct StatType {
    name: String,
    unit: String,
    category: i64,
    factors: Vec<(String, String)>,
}

fn load_types(file: &File, group: &str) -> Result<Option<HashMap<i64, StatType>>, String> {
    let types_path = format!("{group}/StatisticsType");
    match file.dataset(&types_path) {
        Ok(_) => {}
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!(
                "the Imaris statistic types of `{group}` cannot be opened: {error}"
            ));
        }
    }
    let Some(types) = read_records(file, &types_path)? else {
        return Err(format!(
            "the Imaris statistic types of `{group}` are not a record dataset"
        ));
    };
    match file.dataset(&format!("{group}/StatisticsValue")) {
        Ok(_) => {}
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!(
                "the Imaris statistics values of `{group}` cannot be opened: {error}"
            ));
        }
    }
    let mut factors: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    if let Some(factor_records) = read_records(file, &format!("{group}/Factor"))?
        && let (Some(list), Some(name), Some(level)) = (
            factor_records.col("ID_List"),
            factor_records.col("Name"),
            factor_records.col("Level"),
        )
    {
        for row in &factor_records.rows {
            if let Some(id) = row[list].number() {
                factors
                    .entry(id as i64)
                    .or_default()
                    .push((row[name].text(), row[level].text()));
            }
        }
    }
    let (Some(id), Some(category), Some(name)) =
        (types.col("ID"), types.col("ID_Category"), types.col("Name"))
    else {
        return Err(format!(
            "the Imaris statistic types of `{group}` hold no id, category or name column"
        ));
    };
    let list = types.col("ID_FactorList");
    let unit = types.col("Unit");
    let mut out = HashMap::new();
    for row in &types.rows {
        let Some(tid) = row[id].number() else {
            continue;
        };
        out.insert(
            tid as i64,
            StatType {
                name: row[name].text(),
                unit: unit.map_or_else(String::new, |col| row[col].text()),
                category: row[category].number().map_or(-1, |value| value as i64),
                factors: list
                    .and_then(|col| row[col].number())
                    .and_then(|value| factors.get(&(value as i64)).cloned())
                    .unwrap_or_default(),
            },
        );
    }
    Ok(Some(out))
}

fn load_values(file: &File, group: &str) -> Result<Vec<(i64, i64, i64, f64)>, String> {
    let path = format!("{group}/StatisticsValue");
    match file.dataset(&path) {
        Ok(_) => {}
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(format!(
                "the Imaris statistics values of `{group}` cannot be opened: {error}"
            ));
        }
    }
    let Some(values) = read_records(file, &path)? else {
        return Err(format!(
            "the Imaris statistics values of `{group}` are not a record dataset"
        ));
    };
    let (Some(time), Some(object), Some(kind), Some(value)) = (
        values.col("ID_Time"),
        values.col("ID_Object"),
        values.col("ID_StatisticsType"),
        values.col("Value"),
    ) else {
        return Err(format!(
            "the Imaris statistics values of `{group}` hold no time, object, type or value column"
        ));
    };
    let mut out = Vec::new();
    for row in &values.rows {
        if let (Some(time), Some(object), Some(kind), Some(value)) = (
            row[time].number(),
            row[object].number(),
            row[kind].number(),
            row[value].number(),
        ) {
            out.push((time as i64, object as i64, kind as i64, value));
        }
    }
    Ok(out)
}

struct Pivot {
    attr_factors: Vec<(String, Vec<String>)>,
    stats: Vec<(String, String, Vec<i64>)>,
    rows: Vec<(i64, i64)>,
}

type ObjectFactors<'a> = HashMap<(i64, i64, &'a str, &'a str), BTreeSet<&'a str>>;

type StatColumns = BTreeMap<(String, Vec<(String, String)>), (String, Vec<i64>)>;

fn pivot(types: &HashMap<i64, StatType>, values: &[(i64, i64, i64, f64)], category: i64) -> Pivot {
    let ids: BTreeSet<i64> = types
        .iter()
        .filter(|(_, held)| held.category == category)
        .map(|(id, _)| *id)
        .collect();
    let mut by_name_factor: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
    for id in &ids {
        let held = &types[id];
        for (factor, level) in &held.factors {
            by_name_factor
                .entry((held.name.as_str(), factor.as_str()))
                .or_default()
                .insert(level.as_str());
        }
    }
    let mut per_object: ObjectFactors<'_> = HashMap::new();
    for (time, object, kind, _) in values {
        if let Some(held) = types.get(kind).filter(|_| ids.contains(kind)) {
            for (factor, level) in &held.factors {
                per_object
                    .entry((*time, *object, held.name.as_str(), factor.as_str()))
                    .or_default()
                    .insert(level.as_str());
            }
        }
    }
    let mut splitting: BTreeSet<&str> = BTreeSet::new();
    for ((_, _, _, factor), levels) in &per_object {
        if levels.len() > 1 {
            splitting.insert(factor);
        }
    }
    let mut all_factors: BTreeSet<&str> = BTreeSet::new();
    for &(_, factor) in by_name_factor.keys() {
        all_factors.insert(factor);
    }
    let attr_factors: Vec<(String, Vec<String>)> = all_factors
        .iter()
        .filter(|factor| !splitting.contains(**factor))
        .filter(|factor| {
            by_name_factor
                .iter()
                .any(|((_, held_factor), levels)| held_factor == *factor && levels.len() > 1)
        })
        .map(|factor| {
            let levels: BTreeSet<&str> = by_name_factor
                .iter()
                .filter(|((_, held_factor), _)| held_factor == factor)
                .flat_map(|(_, levels)| levels.iter().copied())
                .collect();
            (
                (*factor).to_string(),
                levels.into_iter().map(str::to_string).collect(),
            )
        })
        .collect();
    let mut cols: StatColumns = BTreeMap::new();
    let mut order: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut sorted_ids: Vec<i64> = ids.iter().copied().collect();
    sorted_ids.sort_by(|left, right| {
        types[left]
            .name
            .cmp(&types[right].name)
            .then(types[left].factors.cmp(&types[right].factors))
            .then(left.cmp(right))
    });
    for id in sorted_ids {
        let held = &types[&id];
        let qualifier: Vec<(String, String)> = held
            .factors
            .iter()
            .filter(|(factor, _)| splitting.contains(factor.as_str()))
            .cloned()
            .collect();
        let key = (held.name.clone(), qualifier);
        if !cols.contains_key(&key) {
            order.push(key.clone());
        }
        cols.entry(key)
            .or_insert_with(|| (held.unit.clone(), Vec::new()))
            .1
            .push(id);
    }
    let stats = order
        .into_iter()
        .map(|key| {
            let (unit, ids) = cols.remove(&key).unwrap_or_default();
            let name = if key.1.is_empty() {
                key.0
            } else {
                format!(
                    "{} [{}]",
                    key.0,
                    key.1
                        .iter()
                        .map(|(factor, level)| format!("{factor}={level}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            (name, unit, ids)
        })
        .collect();
    let mut rows: BTreeSet<(i64, i64)> = BTreeSet::new();
    for (time, object, kind, _) in values {
        if ids.contains(kind) {
            rows.insert((*time, *object));
        }
    }
    Pivot {
        attr_factors,
        stats,
        rows: rows.into_iter().collect(),
    }
}

fn natural_key(name: &str) -> (String, u64) {
    let digits: String = name
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect();
    let number = digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .unwrap_or(0);
    (name[..name.len() - digits.len()].to_string(), number)
}

fn scene_tables(file: &File) -> Result<Vec<SceneTable>, String> {
    let content = match file.group("Scene8/Content") {
        Ok(group) => group,
        Err(hdf5_pure::Error::Format(hdf5_pure::FormatError::PathNotFound(_))) => {
            return Ok(Vec::new());
        }
        Err(error) => {
            return Err(format!(
                "the Imaris Scene8 content cannot be opened: {error}"
            ));
        }
    };
    let mut objects = content
        .groups()
        .map_err(|error| format!("the Imaris Scene8 content cannot be listed: {error}"))?;
    objects.sort_by_key(|name| natural_key(name));
    let mut out = Vec::new();
    for object in objects {
        let group = format!("Scene8/Content/{object}");
        let name = file
            .group(&group)
            .ok()
            .and_then(|held| held.attrs().ok())
            .and_then(|attrs| attrs.get("Name").and_then(text));
        let Some(types) = load_types(file, &group)? else {
            continue;
        };
        let values = load_values(file, &group)?;
        let categories: BTreeSet<i64> = types.values().map(|held| held.category).collect();
        for category in categories {
            let planned = pivot(&types, &values, category);
            if planned.rows.is_empty() {
                continue;
            }
            let mut columns = vec![
                ColumnInfo {
                    name: "ID".to_string(),
                },
                ColumnInfo {
                    name: "Time".to_string(),
                },
            ];
            let mut stat_columns = vec![StatColumn::Id, StatColumn::Time];
            for (factor, levels) in &planned.attr_factors {
                columns.push(ColumnInfo {
                    name: factor.clone(),
                });
                if levels.iter().all(|level| level.parse::<f64>().is_ok()) {
                    stat_columns.push(StatColumn::Factor(factor.clone(), None));
                } else {
                    stat_columns.push(StatColumn::Factor(factor.clone(), Some(levels.clone())));
                }
            }
            for (name, _, ids) in &planned.stats {
                columns.push(ColumnInfo { name: name.clone() });
                stat_columns.push(StatColumn::Statistic(ids.clone()));
            }
            out.push(SceneTable {
                object: object.clone(),
                object_name: name.clone(),
                category,
                stat_columns,
                columns,
            });
        }
    }
    Ok(out)
}

fn read_scene_table(file: &File, table: &SceneTable) -> Result<Vec<Vec<f64>>, String> {
    let group = format!("Scene8/Content/{}", table.object);
    let types =
        load_types(file, &group)?.ok_or_else(|| format!("{group}: statistics disappeared"))?;
    let values = load_values(file, &group)?;
    let planned = pivot(&types, &values, table.category);
    let row_of: HashMap<(i64, i64), usize> = planned
        .rows
        .iter()
        .enumerate()
        .map(|(index, key)| (*key, index))
        .collect();
    let mut cols: Vec<Vec<f64>> =
        vec![vec![f64::NAN; planned.rows.len()]; table.stat_columns.len()];
    let col_of_type: HashMap<i64, usize> = table
        .stat_columns
        .iter()
        .enumerate()
        .flat_map(|(column, stat)| match stat {
            StatColumn::Statistic(ids) => ids.iter().map(|id| (*id, column)).collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect();
    let factor_col: HashMap<&str, (usize, Option<&Vec<String>>)> = table
        .stat_columns
        .iter()
        .enumerate()
        .filter_map(|(column, stat)| match stat {
            StatColumn::Factor(factor, levels) => {
                Some((factor.as_str(), (column, levels.as_ref())))
            }
            _ => None,
        })
        .collect();
    for (index, (time, object)) in planned.rows.iter().enumerate() {
        cols[0][index] = *object as f64;
        cols[1][index] = *time as f64;
    }
    for (time, object, kind, value) in &values {
        let (Some(&row), Some(&column)) = (row_of.get(&(*time, *object)), col_of_type.get(kind))
        else {
            continue;
        };
        cols[column][row] = *value;
        if let Some(held) = types.get(kind) {
            for (factor, level) in &held.factors {
                let Some(&(factor_column, levels)) = factor_col.get(factor.as_str()) else {
                    continue;
                };
                let parsed = match levels {
                    Some(levels) => levels
                        .iter()
                        .position(|candidate| candidate == level)
                        .map(|position| position as f64),
                    None => level.parse::<f64>().ok(),
                };
                if let Some(parsed) = parsed {
                    cols[factor_column][row] = parsed;
                }
            }
        }
    }
    Ok(cols)
}
