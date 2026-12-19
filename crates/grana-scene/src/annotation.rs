use std::sync::Arc;

use glam::Vec3;
use grana_object::SampleStatistics;
use grana_profile::{Kymograph, Profile, SampleContext};
use grana_volume::Stretch;

use crate::state::{HASH_OFFSET, mix};

const LABELS: [&str; 6] = ["Point", "Distance", "Text", "Angle", "Polyline", "Contour"];
pub const VERTEX_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnnotationTag {
    Point,
    Distance,
    Text,
    Angle,
    Polyline,
    Contour,
}

impl AnnotationTag {
    pub fn index(self) -> usize {
        match self {
            Self::Point => 0,
            Self::Distance => 1,
            Self::Text => 2,
            Self::Angle => 3,
            Self::Polyline => 4,
            Self::Contour => 5,
        }
    }

    pub fn label(self) -> &'static str {
        LABELS[self.index()]
    }

    fn named(self) -> Option<usize> {
        match self {
            Self::Point => Some(0),
            Self::Distance => Some(1),
            Self::Angle => Some(2),
            Self::Polyline => Some(3),
            Self::Contour => Some(4),
            Self::Text => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationKind {
    shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Point([f32; 3]),
    Distance([f32; 3], [f32; 3]),
    Text([f32; 3]),
    Angle {
        vertex: [f32; 3],
        first: [f32; 3],
        second: [f32; 3],
    },
    Polyline(Vec<[f32; 3]>),
    Contour(Vec<[f32; 3]>),
}

impl AnnotationKind {
    pub fn point(at: [f32; 3]) -> Self {
        assert!(finite(at), "an annotation point lies in the volume");
        Self {
            shape: Shape::Point(at),
        }
    }

    pub fn text(at: [f32; 3]) -> Self {
        assert!(finite(at), "an annotation text lies in the volume");
        Self {
            shape: Shape::Text(at),
        }
    }

    pub fn distance(from: [f32; 3], to: [f32; 3]) -> Self {
        assert!(
            finite(from) && finite(to) && from != to,
            "an annotation distance spans two finite points"
        );
        Self {
            shape: Shape::Distance(from, to),
        }
    }

    pub fn angle(vertex: [f32; 3], first: [f32; 3], second: [f32; 3]) -> Self {
        assert!(
            finite(vertex) && finite(first) && finite(second),
            "an annotation angle names finite points"
        );
        assert!(
            vertex != first && vertex != second,
            "an annotation angle spans two arms"
        );
        Self {
            shape: Shape::Angle {
                vertex,
                first,
                second,
            },
        }
    }

    pub fn polyline(points: Vec<[f32; 3]>) -> Self {
        Self::try_polyline(points)
            .expect("an annotation polyline names ordered distinct finite points")
    }

    pub fn contour(points: Vec<[f32; 3]>) -> Self {
        Self::try_contour(points)
            .expect("an annotation contour encloses an area with distinct finite corners")
    }

    pub fn try_polyline(points: Vec<[f32; 3]>) -> Option<Self> {
        Self::validated(AnnotationTag::Polyline, points)
    }

    pub fn try_contour(points: Vec<[f32; 3]>) -> Option<Self> {
        Self::validated(AnnotationTag::Contour, points)
    }

    pub fn tag(&self) -> AnnotationTag {
        match &self.shape {
            Shape::Point(_) => AnnotationTag::Point,
            Shape::Distance(..) => AnnotationTag::Distance,
            Shape::Text(_) => AnnotationTag::Text,
            Shape::Angle { .. } => AnnotationTag::Angle,
            Shape::Polyline(_) => AnnotationTag::Polyline,
            Shape::Contour(_) => AnnotationTag::Contour,
        }
    }

    pub fn anchor(&self) -> [f32; 3] {
        match &self.shape {
            Shape::Point(at) | Shape::Distance(at, _) | Shape::Text(at) => *at,
            Shape::Angle { vertex, .. } => *vertex,
            Shape::Polyline(points) | Shape::Contour(points) => points[0],
        }
    }

    pub fn end(&self) -> Option<[f32; 3]> {
        match &self.shape {
            Shape::Distance(_, to) => Some(*to),
            Shape::Angle { second, .. } => Some(*second),
            Shape::Point(_) | Shape::Text(_) | Shape::Polyline(_) | Shape::Contour(_) => None,
        }
    }

    pub fn first(&self) -> Option<[f32; 3]> {
        match &self.shape {
            Shape::Angle { first, .. } => Some(*first),
            Shape::Point(_)
            | Shape::Distance(..)
            | Shape::Text(_)
            | Shape::Polyline(_)
            | Shape::Contour(_) => None,
        }
    }

    pub fn vertices(&self) -> Option<&[[f32; 3]]> {
        match &self.shape {
            Shape::Polyline(points) | Shape::Contour(points) => Some(points),
            Shape::Point(_) | Shape::Distance(..) | Shape::Text(_) | Shape::Angle { .. } => None,
        }
    }

    pub fn closed(&self) -> bool {
        matches!(self.shape, Shape::Contour(_))
    }

    pub fn segment_count(&self) -> Option<usize> {
        match &self.shape {
            Shape::Polyline(points) => Some(points.len() - 1),
            Shape::Contour(points) => Some(points.len()),
            Shape::Point(_) | Shape::Distance(..) | Shape::Text(_) | Shape::Angle { .. } => None,
        }
    }

    pub fn segment(&self, segment: usize) -> Option<([f32; 3], [f32; 3])> {
        let points = self.vertices()?;
        if segment >= self.segment_count()? {
            return None;
        }
        Some((points[segment], points[(segment + 1) % points.len()]))
    }

    pub fn midpoint(&self, segment: usize) -> Option<[f32; 3]> {
        let (from, to) = self.segment(segment)?;
        Some([0, 1, 2].map(|axis| 0.5 * (from[axis] + to[axis])))
    }

    pub fn length(&self) -> Option<f32> {
        match &self.shape {
            Shape::Distance(from, to) => Some(distance(*from, *to)),
            Shape::Polyline(points) => Some(path_length(points, false)),
            Shape::Contour(points) => Some(path_length(points, true)),
            Shape::Point(_) | Shape::Text(_) | Shape::Angle { .. } => None,
        }
    }

    pub fn area(&self) -> Option<f32> {
        match &self.shape {
            Shape::Contour(points) => Some(vector_area(points)),
            Shape::Point(_)
            | Shape::Distance(..)
            | Shape::Text(_)
            | Shape::Angle { .. }
            | Shape::Polyline(_) => None,
        }
    }

    pub fn degrees(&self) -> Option<f32> {
        let Shape::Angle {
            vertex,
            first,
            second,
        } = &self.shape
        else {
            return None;
        };
        let arm = |point: [f32; 3]| {
            Vec3::new(
                point[0] - vertex[0],
                point[1] - vertex[1],
                point[2] - vertex[2],
            )
        };
        let first = arm(*first);
        let second = arm(*second);
        let first_length = first.length();
        let second_length = second.length();
        if first_length <= 0.0
            || second_length <= 0.0
            || !first_length.is_finite()
            || !second_length.is_finite()
        {
            return None;
        }
        let cosine = (first / first_length)
            .dot(second / second_length)
            .clamp(-1.0, 1.0);
        Some(cosine.acos().to_degrees())
    }

    pub fn as_point(&self) -> Option<[f32; 3]> {
        match &self.shape {
            Shape::Point(at) => Some(*at),
            Shape::Distance(..)
            | Shape::Text(_)
            | Shape::Angle { .. }
            | Shape::Polyline(_)
            | Shape::Contour(_) => None,
        }
    }

    pub fn translated(&self, offset: [f32; 3]) -> Self {
        match &self.shape {
            Shape::Point(at) => Self::point(add(*at, offset)),
            Shape::Distance(from, to) => Self::distance(add(*from, offset), add(*to, offset)),
            Shape::Text(at) => Self::text(add(*at, offset)),
            Shape::Angle {
                vertex,
                first,
                second,
            } => Self::angle(
                add(*vertex, offset),
                add(*first, offset),
                add(*second, offset),
            ),
            Shape::Polyline(points) => Self::polyline(
                points
                    .iter()
                    .map(|point| add(*point, offset))
                    .collect::<Vec<_>>(),
            ),
            Shape::Contour(points) => Self::contour(
                points
                    .iter()
                    .map(|point| add(*point, offset))
                    .collect::<Vec<_>>(),
            ),
        }
    }

    pub fn with_anchor(&self, anchor: [f32; 3]) -> Self {
        match &self.shape {
            Shape::Point(_) => Self::point(anchor),
            Shape::Distance(_, to) => Self::distance(anchor, *to),
            Shape::Text(_) => Self::text(anchor),
            Shape::Angle { first, second, .. } => Self::angle(anchor, *first, *second),
            Shape::Polyline(_) | Shape::Contour(_) => self.clone(),
        }
    }

    pub fn with_first(&self, first: [f32; 3]) -> Self {
        match &self.shape {
            Shape::Angle { vertex, second, .. } => Self::angle(*vertex, first, *second),
            _ => self.clone(),
        }
    }

    pub fn with_end(&self, end: [f32; 3]) -> Self {
        match &self.shape {
            Shape::Point(_) => Self::point(end),
            Shape::Distance(from, _) => Self::distance(*from, end),
            Shape::Text(_) => Self::text(end),
            Shape::Angle { vertex, first, .. } => Self::angle(*vertex, *first, end),
            Shape::Polyline(_) | Shape::Contour(_) => self.clone(),
        }
    }

    pub fn with_vertex(&self, index: usize, at: [f32; 3]) -> Option<Self> {
        if !finite(at) {
            return None;
        }
        let points = self.vertices()?;
        if index >= points.len() {
            return None;
        }
        let mut next = points.to_vec();
        next[index] = at;
        Self::validated(self.tag(), next)
    }

    pub fn with_inserted(&self, segment: usize, at: [f32; 3]) -> Option<Self> {
        if !finite(at) {
            return None;
        }
        let points = self.vertices()?;
        if segment >= self.segment_count()? {
            return None;
        }
        let mut next = points.to_vec();
        next.insert(segment + 1, at);
        Self::validated(self.tag(), next)
    }

    pub fn insert_midpoint(&self, segment: usize, offset: [f32; 3]) -> Option<Self> {
        if !finite(offset) {
            return None;
        }
        let midpoint = self.midpoint(segment)?;
        self.with_inserted(segment, add(midpoint, offset))
    }

    pub fn remove_vertex(&self, index: usize) -> Option<Self> {
        let points = self.vertices()?;
        if index >= points.len() {
            return None;
        }
        let mut next = points.to_vec();
        next.remove(index);
        Self::validated(self.tag(), next)
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        let scale = |point: [f32; 3]| stretch.dot(point);
        match &self.shape {
            Shape::Point(at) => Self::point(scale(*at)),
            Shape::Distance(from, to) => Self::distance(scale(*from), scale(*to)),
            Shape::Text(at) => Self::text(scale(*at)),
            Shape::Angle {
                vertex,
                first,
                second,
            } => Self::angle(scale(*vertex), scale(*first), scale(*second)),
            Shape::Polyline(points) => {
                Self::polyline(points.iter().map(|point| scale(*point)).collect())
            }
            Shape::Contour(points) => {
                Self::contour(points.iter().map(|point| scale(*point)).collect())
            }
        }
    }

    fn validated(tag: AnnotationTag, points: Vec<[f32; 3]>) -> Option<Self> {
        if !valid(tag, &points) {
            return None;
        }
        Some(Self {
            shape: match tag {
                AnnotationTag::Polyline => Shape::Polyline(points),
                AnnotationTag::Contour => Shape::Contour(points),
                AnnotationTag::Point
                | AnnotationTag::Distance
                | AnnotationTag::Text
                | AnnotationTag::Angle => return None,
            },
        })
    }
}

fn valid(tag: AnnotationTag, points: &[[f32; 3]]) -> bool {
    let count = points.len();
    if count > VERTEX_LIMIT || !points.iter().all(|point| finite(*point)) {
        return false;
    }
    match tag {
        AnnotationTag::Polyline => count >= 2 && points.windows(2).all(|pair| pair[0] != pair[1]),
        AnnotationTag::Contour => {
            count >= 3
                && (0..count).all(|index| points[index] != points[(index + 1) % count])
                && vector_area(points) > 0.0
        }
        AnnotationTag::Point
        | AnnotationTag::Distance
        | AnnotationTag::Text
        | AnnotationTag::Angle => false,
    }
}

fn distance(from: [f32; 3], to: [f32; 3]) -> f32 {
    (0..3)
        .map(|axis| (to[axis] - from[axis]).powi(2))
        .sum::<f32>()
        .sqrt()
}

fn path_length(points: &[[f32; 3]], closed: bool) -> f32 {
    let count = points.len();
    let segments = if closed { count } else { count - 1 };
    (0..segments)
        .map(|index| distance(points[index], points[(index + 1) % count]))
        .sum()
}

fn vector_area(points: &[[f32; 3]]) -> f32 {
    let mut normal = [0.0f64; 3];
    for index in 0..points.len() {
        let from = points[index].map(f64::from);
        let to = points[(index + 1) % points.len()].map(f64::from);
        normal[0] += from[1] * to[2] - from[2] * to[1];
        normal[1] += from[2] * to[0] - from[0] * to[2];
        normal[2] += from[0] * to[1] - from[1] * to[0];
    }
    let magnitude = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    (0.5 * magnitude) as f32
}

fn add(point: [f32; 3], offset: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|axis| point[axis] + offset[axis])
}

fn finite(point: [f32; 3]) -> bool {
    point.iter().all(|value| value.is_finite())
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointSample {
    context: SampleContext,
    channels: Vec<Option<SampleStatistics>>,
}

impl PointSample {
    pub fn new(context: SampleContext, channels: Vec<Option<SampleStatistics>>) -> Self {
        Self { context, channels }
    }

    pub fn context(&self) -> SampleContext {
        self.context
    }

    pub fn channels(&self) -> &[Option<SampleStatistics>] {
        &self.channels
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    name: String,
    visible: bool,
    frame: Option<u32>,
    kind: AnnotationKind,
    profile: Option<Profile>,
    kymograph: Option<Kymograph>,
    samples: Vec<Option<Arc<PointSample>>>,
}

impl Annotation {
    pub fn new(name: impl Into<String>, frame: Option<u32>, kind: AnnotationKind) -> Self {
        let name = name.into();
        assert!(
            !name.trim().is_empty(),
            "an annotation carries a name for its label"
        );
        Self {
            name,
            visible: true,
            frame,
            kind,
            profile: None,
            kymograph: None,
            samples: Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn with_visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn frame(&self) -> Option<u32> {
        self.frame
    }

    pub fn kind(&self) -> AnnotationKind {
        self.kind.clone()
    }

    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_ref()
    }

    pub fn set_profile(&mut self, profile: Option<Profile>) -> bool {
        if let Some(profile) = &profile {
            assert_eq!(
                self.kind.tag(),
                AnnotationTag::Distance,
                "a profile follows a distance annotation"
            );
            assert!(
                self.kind.anchor() == profile.line().from()
                    && self.kind.end() == Some(profile.line().to()),
                "a profile follows the line of its annotation"
            );
        }
        if self.profile == profile {
            return false;
        }
        self.profile = profile;
        true
    }

    pub fn kymograph(&self) -> Option<&Kymograph> {
        self.kymograph.as_ref()
    }

    pub fn set_kymograph(&mut self, kymograph: Option<Kymograph>) -> bool {
        if let Some(kymograph) = &kymograph {
            assert_eq!(
                self.kind.tag(),
                AnnotationTag::Distance,
                "a kymograph follows a distance annotation"
            );
            assert!(
                self.kind.anchor() == kymograph.line().from()
                    && self.kind.end() == Some(kymograph.line().to()),
                "a kymograph follows the line of its annotation"
            );
        }
        if self.kymograph == kymograph {
            return false;
        }
        self.kymograph = kymograph;
        true
    }

    pub fn shown_at(&self, time: u32) -> bool {
        self.visible && self.frame.is_none_or(|frame| frame == time)
    }

    pub fn samples(&self) -> &[Option<Arc<PointSample>>] {
        &self.samples
    }

    pub fn sample_frame(&self, time: u32) -> u32 {
        self.frame.unwrap_or(time)
    }

    pub fn sample(&self, frame: u32) -> Option<&PointSample> {
        self.samples.get(frame as usize)?.as_deref()
    }

    pub fn set_sample(&mut self, frame: u32, sample: PointSample) {
        assert_eq!(
            self.kind.tag(),
            AnnotationTag::Point,
            "a measurement point samples its own frame"
        );
        let index = frame as usize;
        if self.samples.len() <= index {
            self.samples.resize_with(index + 1, || None);
        }
        self.samples[index] = Some(Arc::new(sample));
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self {
            name: self.name.clone(),
            visible: self.visible,
            frame: self.frame,
            kind: self.kind.scaled(stretch),
            profile: self.profile.as_ref().map(|profile| profile.scaled(stretch)),
            kymograph: self
                .kymograph
                .as_ref()
                .map(|kymograph| kymograph.scaled(stretch)),
            samples: self.samples.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnnotationId(u64);

impl AnnotationId {
    pub const FIRST: Self = Self(1);

    pub fn from_raw(raw: u64) -> Option<Self> {
        (raw > 0).then_some(Self(raw))
    }

    pub fn raw(self) -> u64 {
        self.0
    }

    fn issue(&mut self) -> Self {
        let id = *self;
        self.0 = self
            .0
            .checked_add(1)
            .expect("the annotation ids stay inside the counter");
        id
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationState {
    pub entries: Vec<Annotation>,
    pub selected: Option<usize>,
    pub counts: [u32; 5],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Annotations {
    entries: Vec<(AnnotationId, Annotation)>,
    selected: Option<AnnotationId>,
    counts: [u32; 5],
    next: AnnotationId,
}

impl Default for Annotations {
    fn default() -> Self {
        Self::new()
    }
}

impl Annotations {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            selected: None,
            counts: [0; 5],
            next: AnnotationId::FIRST,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Annotation> {
        self.entries.iter().map(|(_, annotation)| annotation)
    }

    pub fn entries(&self) -> impl Iterator<Item = (AnnotationId, &Annotation)> {
        self.entries
            .iter()
            .map(|(id, annotation)| (*id, annotation))
    }

    pub fn get(&self, id: AnnotationId) -> Option<&Annotation> {
        self.entries
            .iter()
            .find(|(held, _)| *held == id)
            .map(|(_, annotation)| annotation)
    }

    pub fn id_at(&self, position: usize) -> Option<AnnotationId> {
        self.entries.get(position).map(|(id, _)| *id)
    }

    pub fn position(&self, id: AnnotationId) -> Option<usize> {
        self.entries.iter().position(|(held, _)| *held == id)
    }

    pub fn selected(&self) -> Option<AnnotationId> {
        self.selected
    }

    pub fn add_point(&mut self, at: [f32; 3], frame: Option<u32>) -> AnnotationId {
        self.push(AnnotationKind::point(at), frame)
    }

    pub fn add_distance(
        &mut self,
        from: [f32; 3],
        to: [f32; 3],
        frame: Option<u32>,
    ) -> AnnotationId {
        self.push(AnnotationKind::distance(from, to), frame)
    }

    pub fn add_text(&mut self, at: [f32; 3], text: &str, frame: Option<u32>) -> AnnotationId {
        self.add(text, frame, AnnotationKind::text(at))
    }

    pub fn add_angle(
        &mut self,
        vertex: [f32; 3],
        first: [f32; 3],
        second: [f32; 3],
        frame: Option<u32>,
    ) -> AnnotationId {
        self.push(AnnotationKind::angle(vertex, first, second), frame)
    }

    pub fn add_polyline(&mut self, points: Vec<[f32; 3]>, frame: Option<u32>) -> AnnotationId {
        self.push(AnnotationKind::polyline(points), frame)
    }

    pub fn add_contour(&mut self, points: Vec<[f32; 3]>, frame: Option<u32>) -> AnnotationId {
        self.push(AnnotationKind::contour(points), frame)
    }

    pub fn add(&mut self, name: &str, frame: Option<u32>, kind: AnnotationKind) -> AnnotationId {
        let id = self.next.issue();
        self.entries.push((id, Annotation::new(name, frame, kind)));
        id
    }

    fn push(&mut self, kind: AnnotationKind, frame: Option<u32>) -> AnnotationId {
        let tag = kind
            .tag()
            .named()
            .expect("a numbered annotation carries a counter");
        let count = self.counts[tag];
        self.counts[tag] += 1;
        let name = format!("{} {}", kind.tag().label(), count + 1);
        self.add(&name, frame, kind)
    }

    pub fn remove(&mut self, id: AnnotationId) -> bool {
        let Some(position) = self.position(id) else {
            return false;
        };
        self.entries.remove(position);
        if self.selected == Some(id) {
            self.selected = None;
        }
        true
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.selected = None;
        self.counts = [0; 5];
    }

    pub fn select(&mut self, id: Option<AnnotationId>) -> bool {
        if id.is_some_and(|id| self.get(id).is_none()) {
            return false;
        }
        if self.selected == id {
            return false;
        }
        self.selected = id;
        true
    }

    pub fn set_visible(&mut self, id: AnnotationId, visible: bool) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        if entry.visible == visible {
            return false;
        }
        entry.visible = visible;
        true
    }

    pub fn set_frame(&mut self, id: AnnotationId, frame: Option<u32>) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        if entry.frame == frame {
            return false;
        }
        entry.frame = frame;
        true
    }

    pub fn set_profile(&mut self, id: AnnotationId, profile: Option<Profile>) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        entry.set_profile(profile)
    }

    pub fn set_kymograph(&mut self, id: AnnotationId, kymograph: Option<Kymograph>) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        entry.set_kymograph(kymograph)
    }

    pub fn set_sample(&mut self, id: AnnotationId, frame: u32, sample: PointSample) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        if entry.kind.tag() != AnnotationTag::Point {
            return false;
        }
        entry.set_sample(frame, sample);
        true
    }

    pub fn set_kind(&mut self, id: AnnotationId, kind: AnnotationKind) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        assert_eq!(
            entry.kind.tag(),
            kind.tag(),
            "an annotation keeps the shape it was created with"
        );
        if entry.kind == kind {
            return false;
        }
        entry.kind = kind;
        entry.profile = None;
        entry.kymograph = None;
        entry.samples.clear();
        true
    }

    pub fn rename(&mut self, id: AnnotationId, name: &str) -> bool {
        if name.trim().is_empty() {
            return false;
        }
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        if entry.name == name {
            return false;
        }
        entry.name = name.to_string();
        true
    }

    pub fn document(&self) -> u64 {
        let mut hash = HASH_OFFSET;
        for (_, entry) in &self.entries {
            for byte in entry.name.bytes() {
                hash = mix(hash, u64::from(byte));
            }
            hash = mix(hash, u64::from(u8::from(entry.visible)));
            hash = mix(hash, entry.frame.map_or(u64::MAX, u64::from));
            hash = mix(hash, entry.kind.tag().index() as u64);
            if let Some(vertices) = entry.kind.vertices() {
                hash = mix(hash, vertices.len() as u64);
                for vertex in vertices {
                    for value in vertex {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                }
            } else {
                for value in entry.kind.anchor() {
                    hash = mix(hash, u64::from(value.to_bits()));
                }
                if let Some(first) = entry.kind.first() {
                    for value in first {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                }
                if let Some(end) = entry.kind.end() {
                    for value in end {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                }
            }
            hash = mix(hash, u64::from(entry.profile.is_some()));
            if let Some(profile) = &entry.profile {
                hash = mix(hash, u64::from(profile.context().frame()));
                hash = mix(hash, profile.context().digest());
                hash = mix(hash, u64::from(profile.spacing().to_bits()));
                for name in profile.names() {
                    for byte in name.bytes() {
                        hash = mix(hash, u64::from(byte));
                    }
                }
                hash = mix(hash, profile.samples().len() as u64);
                for sample in profile.samples() {
                    hash = mix(hash, u64::from(sample.offset().to_bits()));
                    for value in sample.values() {
                        hash = mix(hash, u64::from(value.to_bits()));
                    }
                }
            }
            hash = mix(hash, u64::from(entry.kymograph.is_some()));
            if let Some(kymograph) = &entry.kymograph {
                hash = mix(hash, u64::from(kymograph.spacing().to_bits()));
                hash = mix(hash, kymograph.frame_count() as u64);
                for name in kymograph.names() {
                    for byte in name.bytes() {
                        hash = mix(hash, u64::from(byte));
                    }
                }
                for time in 0..kymograph.frame_count() {
                    if let Some(context) = kymograph.context(time) {
                        hash = mix(hash, u64::from(context.frame()));
                        hash = mix(hash, context.digest());
                    }
                    if let Some(frame) = kymograph.samples(time) {
                        for sample in frame {
                            hash = mix(hash, u64::from(sample.offset().to_bits()));
                            for value in sample.values() {
                                hash = mix(hash, u64::from(value.to_bits()));
                            }
                        }
                    }
                }
            }
        }
        hash
    }

    pub fn state(&self) -> AnnotationState {
        AnnotationState {
            entries: self.iter().cloned().collect(),
            selected: self
                .selected
                .map(|id| self.position(id).expect("the selected annotation is held")),
            counts: self.counts,
        }
    }

    pub fn scaled(&self, stretch: Stretch) -> Self {
        Self {
            entries: self
                .entries
                .iter()
                .map(|(id, entry)| (*id, entry.scaled(stretch)))
                .collect(),
            selected: self.selected,
            counts: self.counts,
            next: self.next,
        }
    }

    pub fn restore(&mut self, state: AnnotationState) {
        let AnnotationState {
            entries,
            selected,
            counts,
        } = state;
        assert!(
            selected.is_none_or(|position| position < entries.len()),
            "the selected annotation belongs to the scene"
        );
        let allocated = numbers(&entries);
        let mut next = self.next;
        let entries = entries
            .into_iter()
            .map(|annotation| (next.issue(), annotation))
            .collect::<Vec<_>>();
        self.next = next;
        self.entries = entries;
        self.selected = selected.and_then(|position| self.id_at(position));
        self.counts = std::array::from_fn(|slot| counts[slot].max(allocated[slot]));
    }

    fn entry_mut(&mut self, id: AnnotationId) -> Option<&mut Annotation> {
        self.entries
            .iter_mut()
            .find(|(held, _)| *held == id)
            .map(|(_, annotation)| annotation)
    }
}

fn numbers(entries: &[Annotation]) -> [u32; 5] {
    let mut highest = [0u32; 5];
    for annotation in entries {
        let Some(tag) = annotation.kind().tag().named() else {
            continue;
        };
        let prefix = annotation.kind().tag().label();
        let Some(number) = annotation.name().strip_prefix(prefix) else {
            continue;
        };
        let Some(number) = number.trim().parse::<u32>().ok() else {
            continue;
        };
        highest[tag] = highest[tag].max(number);
    }
    highest
}
