use std::collections::HashMap;

use grana_object::{
    LinkConfidence, ObjectId, RADIUS_PER_SIGMA, SolvedConfidence, Spot, TrackLink, TrackSet,
};

use crate::error::Error;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detection {
    id: u64,
    time: u32,
    position: [f32; 3],
    radii: [f32; 3],
    quality: f32,
}

impl Detection {
    pub fn new(id: u64, time: u32, position: [f32; 3], radii: [f32; 3], quality: f32) -> Self {
        assert!(
            position.iter().all(|value| value.is_finite()),
            "a detection lies at a finite position"
        );
        assert!(
            radii.iter().all(|value| value.is_finite() && *value > 0.0),
            "a detection spans a positive radius on every axis"
        );
        assert!(
            quality.is_finite(),
            "a detection carries a finite quality contrast"
        );
        Self {
            id,
            time,
            position,
            radii,
            quality,
        }
    }

    pub fn id(self) -> u64 {
        self.id
    }

    pub fn time(self) -> u32 {
        self.time
    }

    pub fn position(self) -> [f32; 3] {
        self.position
    }

    pub fn radii(self) -> [f32; 3] {
        self.radii
    }

    pub fn radius(self) -> f32 {
        self.radii[0].max(self.radii[1]).max(self.radii[2])
    }

    pub fn quality(self) -> f32 {
        self.quality
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    source: u64,
    target: u64,
    confidence: LinkConfidence,
}

impl Edge {
    pub fn new(source: u64, target: u64) -> Self {
        Self {
            source,
            target,
            confidence: LinkConfidence::Manual,
        }
    }

    pub fn solved(source: u64, target: u64, confidence: SolvedConfidence) -> Self {
        Self {
            source,
            target,
            confidence: LinkConfidence::Solved(confidence),
        }
    }

    pub fn source(self) -> u64 {
        self.source
    }

    pub fn target(self) -> u64 {
        self.target
    }

    pub fn confidence(self) -> LinkConfidence {
        self.confidence
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lineage {
    detections: Vec<Detection>,
    edges: Vec<Edge>,
}

impl Lineage {
    pub fn new(mut detections: Vec<Detection>, mut edges: Vec<Edge>) -> Result<Self, Error> {
        detections.sort_by_key(|detection| (detection.time, detection.id));
        let mut slots: HashMap<u64, usize> = HashMap::with_capacity(detections.len());
        for (slot, detection) in detections.iter().enumerate() {
            if slots.insert(detection.id, slot).is_some() {
                return Err(Error::Format {
                    detail: format!("the detection {} appears twice", detection.id),
                });
            }
        }
        edges.sort_by_key(|edge| (edge.source, edge.target));
        if edges
            .windows(2)
            .any(|pair| pair[0].source == pair[1].source && pair[0].target == pair[1].target)
        {
            return Err(Error::Format {
                detail: "an edge appears twice".to_string(),
            });
        }
        let mut parents: HashMap<u64, Vec<u64>> = HashMap::with_capacity(edges.len());
        for edge in &edges {
            let source = *slots.get(&edge.source).ok_or_else(|| Error::Format {
                detail: format!("the link starts at the unknown spot {}", edge.source),
            })?;
            let target = *slots.get(&edge.target).ok_or_else(|| Error::Format {
                detail: format!("the link ends at the unknown spot {}", edge.target),
            })?;
            if edge.source == edge.target {
                return Err(Error::Format {
                    detail: format!("the spot {} links to itself", edge.source),
                });
            }
            if detections[source].time >= detections[target].time {
                return Err(Error::Format {
                    detail: format!(
                        "the link {} to {} does not advance in time",
                        edge.source, edge.target
                    ),
                });
            }
            let previous = parents.entry(edge.target).or_default();
            if previous.len() == 2 {
                return Err(Error::Format {
                    detail: format!("the spot {} follows more than two spots", edge.target),
                });
            }
            previous.push(edge.source);
        }
        Ok(Self { detections, edges })
    }

    pub fn detections(&self) -> &[Detection] {
        &self.detections
    }

    pub fn object_id(&self, slot: usize) -> ObjectId {
        assert!(
            slot < self.detections.len(),
            "an imported spot names a detection of the lineage"
        );
        ObjectId::new(slot as u32 + 1)
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub fn len(&self) -> usize {
        self.detections.len()
    }

    pub fn is_empty(&self) -> bool {
        self.detections.is_empty()
    }

    pub fn frames(&self) -> Vec<u32> {
        let mut times = self
            .detections
            .iter()
            .map(|detection| detection.time)
            .collect::<Vec<_>>();
        times.dedup();
        times
    }

    pub fn spots(&self) -> Vec<(u32, Vec<Spot>, Vec<ObjectId>)> {
        let mut frames: Vec<(u32, Vec<Spot>, Vec<ObjectId>)> = Vec::new();
        for (slot, detection) in self.detections.iter().enumerate() {
            let spot = Spot::gaussian(
                detection.position,
                detection.radii.map(|radius| radius / RADIUS_PER_SIGMA),
                detection.quality,
            );
            match frames.last_mut() {
                Some((time, spots, ids)) if *time == detection.time => {
                    spots.push(spot);
                    ids.push(self.object_id(slot));
                }
                _ => frames.push((detection.time, vec![spot], vec![self.object_id(slot)])),
            }
        }
        frames
    }

    pub fn tracks(&self, frame_interval: f32) -> Result<TrackSet, Error> {
        let mut keys: HashMap<u64, (u32, ObjectId)> = HashMap::with_capacity(self.detections.len());
        let mut nodes = Vec::with_capacity(self.detections.len());
        for (slot, detection) in self.detections.iter().enumerate() {
            let id = self.object_id(slot);
            keys.insert(detection.id, (detection.time, id));
            nodes.push((detection.time, id, detection.position));
        }
        let edges = self
            .edges
            .iter()
            .map(|edge| (keys[&edge.source], keys[&edge.target]))
            .collect::<Vec<_>>();
        let set = TrackSet::linked(frame_interval, &nodes, &edges)
            .map_err(|fault| Error::Format {
                detail: fault.to_string(),
            })?
            .ok_or_else(|| Error::Format {
                detail: "the lineage holds no spot to track".to_string(),
            })?;
        let mut confidences = HashMap::with_capacity(self.edges.len());
        for (edge, (source, target)) in self.edges.iter().zip(&edges) {
            let parent = set
                .track_at(source.0, source.1)
                .expect("an edge starts at a detection of its lineage");
            let child = set
                .track_at(target.0, target.1)
                .expect("an edge ends at a detection of its lineage");
            if parent != child {
                confidences.insert((parent, child), edge.confidence);
            }
        }
        let links = set
            .links()
            .iter()
            .map(|link| match confidences[&(link.parent(), link.child())] {
                LinkConfidence::Solved(confidence) => {
                    TrackLink::solved(link.parent(), link.child(), link.kind(), confidence)
                }
                LinkConfidence::Manual => TrackLink::new(link.parent(), link.child(), link.kind()),
            })
            .collect::<Vec<_>>();
        TrackSet::try_with_links(frame_interval, set.tracks().to_vec(), links).map_err(|fault| {
            Error::Format {
                detail: fault.to_string(),
            }
        })
    }

    pub(crate) fn tracklets(&self) -> Vec<u64> {
        self.partition(true)
    }

    pub(crate) fn lineages(&self) -> Vec<u64> {
        self.partition(false)
    }

    fn partition(&self, tracklet: bool) -> Vec<u64> {
        let slots = self.slots();
        let mut incoming = vec![0u32; self.detections.len()];
        let mut outgoing = vec![0u32; self.detections.len()];
        for edge in &self.edges {
            outgoing[slots[&edge.source]] += 1;
            incoming[slots[&edge.target]] += 1;
        }
        let mut adjacency = vec![Vec::new(); self.detections.len()];
        for edge in &self.edges {
            let source = slots[&edge.source];
            let target = slots[&edge.target];
            if tracklet && (outgoing[source] != 1 || incoming[target] != 1) {
                continue;
            }
            adjacency[source].push(target);
            if !tracklet {
                adjacency[target].push(source);
            }
        }
        let mut ids = vec![u64::MAX; self.detections.len()];
        let mut stack = Vec::new();
        let mut next = 0u64;
        for start in 0..self.detections.len() {
            if ids[start] != u64::MAX {
                continue;
            }
            ids[start] = next;
            stack.push(start);
            while let Some(node) = stack.pop() {
                for &neighbour in &adjacency[node] {
                    if ids[neighbour] == u64::MAX {
                        ids[neighbour] = next;
                        stack.push(neighbour);
                    }
                }
            }
            next += 1;
        }
        ids
    }

    fn slots(&self) -> HashMap<u64, usize> {
        self.detections
            .iter()
            .enumerate()
            .map(|(slot, detection)| (detection.id, slot))
            .collect()
    }
}
