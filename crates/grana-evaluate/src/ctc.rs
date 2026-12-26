use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::mask::{self, Mask};

const NS_WEIGHT: f64 = 5.0;
const FN_WEIGHT: f64 = 10.0;
const FP_WEIGHT: f64 = 1.0;
const ED_WEIGHT: f64 = 1.0;
const EA_WEIGHT: f64 = 1.5;
const EC_WEIGHT: f64 = 1.0;

#[derive(Clone, Debug)]
pub struct CtcEvaluation {
    pub frames: u64,
    pub seg: f64,
    pub det: f64,
    pub tra: f64,
    pub op: f64,
    pub seg_objects: u64,
    pub truth_nodes: u64,
    pub predicted_nodes: u64,
    pub truth_edges: u64,
    pub predicted_edges: u64,
    pub matched_nodes: u64,
    pub matched_pred: u64,
    pub fp_nodes: u64,
    pub fn_nodes: u64,
    pub ns_nodes: u64,
    pub fp_edges: u64,
    pub fn_edges: u64,
    pub ws_edges: u64,
    pub aogm: f64,
    pub aogm0: f64,
}

pub fn looks_like_ctc(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    path.join("res_track.txt").is_file()
        || path.join("man_track.txt").is_file()
        || path.join("TRA").is_dir()
        || path.join("SEG").is_dir()
}

#[derive(Clone, Copy, Debug)]
struct TrackRow {
    id: u32,
    start: u32,
    end: u32,
    parent: u32,
}

struct Graph {
    nodes: HashMap<(u32, u32), usize>,
    keys: Vec<(u32, u32)>,
    edges: HashSet<(usize, usize)>,
    intertrack: HashSet<(usize, usize)>,
}

impl Graph {
    fn build(rows: &[TrackRow]) -> Result<Self, Error> {
        if rows.is_empty() {
            return Err(Error::Invalid {
                detail: "the track file holds no track".to_string(),
            });
        }
        let mut nodes = HashMap::new();
        let mut keys = Vec::new();
        let mut node_track = Vec::new();
        let mut by_id = HashMap::new();
        for row in rows {
            if row.id == 0 {
                return Err(Error::Invalid {
                    detail: "a track id is positive".to_string(),
                });
            }
            if by_id.insert(row.id, *row).is_some() {
                return Err(Error::Invalid {
                    detail: format!("the track id {} appears twice", row.id),
                });
            }
            if row.start > row.end {
                return Err(Error::Invalid {
                    detail: format!(
                        "the track {} starts at frame {} after its end frame {}",
                        row.id, row.start, row.end
                    ),
                });
            }
            for time in row.start..=row.end {
                let key = (time, row.id);
                nodes.entry(key).or_insert_with(|| {
                    let index = keys.len();
                    keys.push(key);
                    node_track.push(row.id);
                    index
                });
            }
        }
        for row in rows {
            if row.parent != 0 {
                let parent = by_id.get(&row.parent).ok_or_else(|| Error::Invalid {
                    detail: format!(
                        "the track {} names the missing parent {}",
                        row.id, row.parent
                    ),
                })?;
                if parent.end >= row.start {
                    return Err(Error::Invalid {
                        detail: format!(
                            "the daughter track {} starts at frame {} before its parent {} ends at frame {}",
                            row.id, row.start, row.parent, parent.end
                        ),
                    });
                }
            }
        }
        let mut edges = HashSet::new();
        for row in rows {
            for time in row.start..row.end {
                let source = nodes[&(time, row.id)];
                let target = nodes[&(time + 1, row.id)];
                edges.insert((source, target));
            }
            if row.parent != 0 {
                let parent = by_id[&row.parent];
                let source = nodes[&(parent.end, parent.id)];
                let target = nodes[&(row.start, row.id)];
                edges.insert((source, target));
            }
        }
        let intertrack = edges
            .iter()
            .copied()
            .filter(|(source, target)| node_track[*source] != node_track[*target])
            .collect();
        Ok(Self {
            nodes,
            keys,
            edges,
            intertrack,
        })
    }

    fn frame_labels(&self) -> BTreeMap<u32, Vec<u32>> {
        let mut frames: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for &(time, label) in &self.keys {
            frames.entry(time).or_default().push(label);
        }
        frames
    }
}

struct Frames {
    files: BTreeMap<u32, PathBuf>,
}

impl Frames {
    fn open(dir: &Path, prefixes: &[&str]) -> Result<Self, Error> {
        let entries = std::fs::read_dir(dir).map_err(|error| Error::Read {
            path: dir.display().to_string(),
            detail: error.to_string(),
        })?;
        let mut files = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|error| Error::Read {
                path: dir.display().to_string(),
                detail: error.to_string(),
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !matches!(extension.as_str(), "tif" | "tiff" | "png") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let Some(frame) = frame_of(&stem, prefixes) else {
                continue;
            };
            if files.insert(frame, path).is_some() {
                return Err(Error::Invalid {
                    detail: format!("{dir:?} holds two masks for frame {frame}"),
                });
            }
        }
        if files.is_empty() {
            return Err(Error::Invalid {
                detail: format!(
                    "{} holds no frame mask named {}<digits>.tif",
                    dir.display(),
                    prefixes.join(" or ")
                ),
            });
        }
        Ok(Self { files })
    }

    fn get(&self, frame: u32) -> Result<Option<Mask>, Error> {
        match self.files.get(&frame) {
            Some(path) => Ok(Some(mask::open_single(path)?)),
            None => Ok(None),
        }
    }

    fn contains_label(&self, label: u32) -> Result<bool, Error> {
        for path in self.files.values() {
            if mask::open_single(path)?.areas().contains_key(&label) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn frames(&self) -> Vec<u32> {
        self.files.keys().copied().collect()
    }
}

fn frame_of(stem: &str, prefixes: &[&str]) -> Option<u32> {
    for prefix in prefixes {
        let lower = prefix.to_ascii_lowercase();
        let Some(rest) = stem.strip_prefix(lower.as_str()) else {
            continue;
        };
        if rest.is_empty() || !rest.starts_with(|character: char| character.is_ascii_digit()) {
            continue;
        }
        let digits: String = rest
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .collect();
        if let Ok(frame) = digits.parse::<u32>() {
            return Some(frame);
        }
    }
    None
}

fn slice_of(stem: &str, prefixes: &[&str]) -> Option<(u32, u32)> {
    for prefix in prefixes {
        let lower = prefix.to_ascii_lowercase();
        let Some(rest) = stem.strip_prefix(lower.as_str()) else {
            continue;
        };
        let Some(rest) = rest.strip_prefix('_') else {
            continue;
        };
        let Some((frame, slice)) = rest.split_once('_') else {
            continue;
        };
        if frame.is_empty()
            || slice.is_empty()
            || !frame.chars().all(|character| character.is_ascii_digit())
            || !slice.chars().all(|character| character.is_ascii_digit())
        {
            continue;
        }
        if let (Ok(frame), Ok(slice)) = (frame.parse::<u32>(), slice.parse::<u32>()) {
            return Some((frame, slice));
        }
    }
    None
}

struct SegAnnotated {
    frame: u32,
    slice: Option<u32>,
    path: PathBuf,
}

fn open_seg_annotated(dir: &Path, prefixes: &[&str]) -> Result<Vec<SegAnnotated>, Error> {
    let entries = std::fs::read_dir(dir).map_err(|error| Error::Read {
        path: dir.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut annotations = Vec::new();
    let mut keys = HashSet::new();
    for entry in entries {
        let entry = entry.map_err(|error| Error::Read {
            path: dir.display().to_string(),
            detail: error.to_string(),
        })?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(extension.as_str(), "tif" | "tiff" | "png") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (frame, slice) = match slice_of(&stem, prefixes) {
            Some((frame, slice)) => (frame, Some(slice)),
            None => match frame_of(&stem, prefixes) {
                Some(frame) => (frame, None),
                None => continue,
            },
        };
        if !keys.insert((frame, slice)) {
            return Err(Error::Invalid {
                detail: format!(
                    "{dir:?} holds two segmentation masks for frame {frame} slice {slice:?}"
                ),
            });
        }
        annotations.push(SegAnnotated { frame, slice, path });
    }
    if annotations.is_empty() {
        return Err(Error::Invalid {
            detail: format!(
                "{} holds no frame or slice mask named {}<digits>.tif or {}_<frame>_<slice>.tif",
                dir.display(),
                prefixes.join(" or "),
                prefixes.join(" or ")
            ),
        });
    }
    annotations.sort_by_key(|annotation| (annotation.frame, annotation.slice));
    Ok(annotations)
}

fn read_tracks(path: &Path) -> Result<Vec<TrackRow>, Error> {
    let text = std::fs::read_to_string(path).map_err(|error| Error::Read {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() != 4 {
            return Err(Error::Invalid {
                detail: format!(
                    "{} line {} holds {} fields where a CTC track row holds 4",
                    path.display(),
                    index + 1,
                    fields.len()
                ),
            });
        }
        let parse = |value: &str| {
            value.parse::<u32>().map_err(|_| Error::Invalid {
                detail: format!(
                    "{} line {} holds the invalid track field {value}",
                    path.display(),
                    index + 1
                ),
            })
        };
        let row = TrackRow {
            id: parse(fields[0])?,
            start: parse(fields[1])?,
            end: parse(fields[2])?,
            parent: parse(fields[3])?,
        };
        if !seen.insert(row.id) {
            return Err(Error::Invalid {
                detail: format!("{} names the track id {} twice", path.display(), row.id),
            });
        }
        rows.push(row);
    }
    Ok(rows)
}

fn find_track_file(dir: &Path, names: &[&str]) -> Result<PathBuf, Error> {
    for name in names {
        let path = dir.join(name);
        if path.is_file() {
            return Ok(path);
        }
    }
    let entries = std::fs::read_dir(dir).map_err(|error| Error::Read {
        path: dir.display().to_string(),
        detail: error.to_string(),
    })?;
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|name| name.ends_with("_track.txt"))
        {
            found.push(path);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Error::Invalid {
            detail: format!(
                "{} holds no track file named {}",
                dir.display(),
                names.join(" or ")
            ),
        }),
        _ => Err(Error::Invalid {
            detail: format!(
                "{} holds several track files; keep one res_track.txt",
                dir.display()
            ),
        }),
    }
}

struct Sequence {
    graph: Graph,
    frames: Frames,
}

fn load_sequence(
    dir: &Path,
    track_names: &[&str],
    mask_prefixes: &[&str],
) -> Result<Sequence, Error> {
    let track_file = find_track_file(dir, track_names)?;
    let mut rows = read_tracks(&track_file)?;
    let frames = Frames::open(dir, mask_prefixes)?;
    let mut index = 0;
    while index < rows.len() {
        let row = rows[index];
        if row.start > row.end && !frames.contains_label(row.id)? {
            rows.remove(index);
        } else {
            index += 1;
        }
    }
    let graph = Graph::build(&rows)?;
    Ok(Sequence { graph, frames })
}

fn resolve_truth(path: &Path) -> Result<(PathBuf, Option<PathBuf>), Error> {
    let tra = path.join("TRA");
    let seg = path.join("SEG");
    if tra.is_dir() {
        let seg = seg.is_dir().then_some(seg);
        return Ok((tra, seg));
    }
    if seg.is_dir() && path.join("man_track.txt").is_file() {
        return Ok((path.to_path_buf(), Some(seg)));
    }
    if seg.is_dir() && path.file_name().is_some_and(|name| name == "TRA") {
        return Ok((path.to_path_buf(), Some(seg)));
    }
    if path
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name == "TRA")
        && let Some(parent) = path.parent()
    {
        let sibling = parent.join("SEG");
        if sibling.is_dir() {
            return Ok((path.to_path_buf(), Some(sibling)));
        }
    }
    if path.join("SEG").is_dir() {
        return Ok((path.to_path_buf(), Some(seg)));
    }
    Ok((path.to_path_buf(), None))
}

pub fn evaluate(
    prediction: &Path,
    truth: &Path,
    penalize_extra: bool,
) -> Result<CtcEvaluation, Error> {
    let (truth_dir, seg_dir) = resolve_truth(truth)?;
    let predicted = load_sequence(prediction, &["res_track.txt"], &["mask"])?;
    let expected = load_sequence(
        &truth_dir,
        &["man_track.txt", "res_track.txt"],
        &["man_track", "mask"],
    )?;
    let seg = match &seg_dir {
        Some(dir) => evaluate_seg(&predicted, dir)?,
        None => evaluate_seg_from_tracking(&predicted, &expected)?,
    };
    let (seg_score, seg_objects) = seg;
    let matching = match_nodes(
        &expected.graph,
        &predicted.graph,
        &expected.frames,
        &predicted.frames,
    )?;
    let gt_frames = expected.frames.frames();
    let frames = gt_frames
        .iter()
        .chain(predicted.frames.frames().iter())
        .copied()
        .max()
        .map_or(0, |frame| u64::from(frame) + 1);
    let truth_nodes = expected.graph.keys.len() as u64;
    let predicted_nodes = predicted.graph.keys.len() as u64;
    let truth_edges = expected.graph.edges.len() as u64;
    let predicted_edges = predicted.graph.edges.len() as u64;
    let fn_nodes = truth_nodes.saturating_sub(matching.matched_gt);
    let fp_nodes = predicted_nodes.saturating_sub(matching.matched_pred);
    let ns_nodes = matching.matched_gt.saturating_sub(matching.matched_pred);

    let mut fp_edges = 0u64;
    let mut fn_edges = 0u64;
    let mut ws_edges = 0u64;
    for &edge in &predicted.graph.edges {
        let (source, target) = edge;
        if let (Some(&gt_source), Some(&gt_target)) = (
            matching.pred_to_gt.get(&source),
            matching.pred_to_gt.get(&target),
        ) {
            let expected_edge = (gt_source, gt_target);
            if !expected.graph.edges.contains(&expected_edge) {
                fp_edges += 1;
            } else if predicted.graph.intertrack.contains(&edge)
                != expected.graph.intertrack.contains(&expected_edge)
            {
                ws_edges += 1;
            }
        }
    }
    for &edge in &expected.graph.edges {
        let (source, target) = edge;
        if !matching.gt_matched.contains(&source) || !matching.gt_matched.contains(&target) {
            fn_edges += 1;
            continue;
        }
        match (
            matching.gt_to_pred.get(&source),
            matching.gt_to_pred.get(&target),
        ) {
            (Some(&pred_source), Some(&pred_target)) => {
                if !matching.induced_edges.contains(&(pred_source, pred_target)) {
                    fn_edges += 1;
                }
            }
            _ => fn_edges += 1,
        }
    }
    let aogm = NS_WEIGHT * ns_nodes as f64
        + FN_WEIGHT * fn_nodes as f64
        + FP_WEIGHT * fp_nodes as f64
        + ED_WEIGHT * fp_edges as f64
        + EA_WEIGHT * fn_edges as f64
        + EC_WEIGHT * ws_edges as f64;
    let aogm0 = FN_WEIGHT * truth_nodes as f64 + EA_WEIGHT * truth_edges as f64;
    let tra = normalize(aogm, aogm0);
    let fp_weight = if penalize_extra { FP_WEIGHT } else { 0.0 };
    let aogmd =
        NS_WEIGHT * ns_nodes as f64 + FN_WEIGHT * fn_nodes as f64 + fp_weight * fp_nodes as f64;
    let aogmd0 = FN_WEIGHT * truth_nodes as f64;
    let det = normalize(aogmd, aogmd0);
    Ok(CtcEvaluation {
        frames,
        seg: seg_score,
        det,
        tra,
        op: 0.5 * (seg_score + tra),
        seg_objects,
        truth_nodes,
        predicted_nodes,
        truth_edges,
        predicted_edges,
        matched_nodes: matching.matched_gt,
        matched_pred: matching.matched_pred,
        fp_nodes,
        fn_nodes,
        ns_nodes,
        fp_edges,
        fn_edges,
        ws_edges,
        aogm,
        aogm0,
    })
}

fn normalize(aogm: f64, reference: f64) -> f64 {
    if reference <= 0.0 {
        return if aogm <= 0.0 { 1.0 } else { 0.0 };
    }
    1.0 - aogm.min(reference) / reference
}

struct NodeMatching {
    matched_gt: u64,
    matched_pred: u64,
    pred_to_gt: HashMap<usize, usize>,
    gt_to_pred: HashMap<usize, usize>,
    gt_matched: HashSet<usize>,
    induced_edges: HashSet<(usize, usize)>,
}

fn match_nodes(
    expected: &Graph,
    predicted: &Graph,
    expected_frames: &Frames,
    predicted_frames: &Frames,
) -> Result<NodeMatching, Error> {
    let mut gt_matched = HashSet::new();
    let mut pred_to_gt = HashMap::new();
    let mut gt_to_pred = HashMap::new();
    let mut frames = BTreeMap::<u32, (Vec<u32>, Vec<u32>)>::new();
    for (time, labels) in expected.frame_labels() {
        frames.entry(time).or_default().0 = labels;
    }
    for (time, labels) in predicted.frame_labels() {
        frames.entry(time).or_default().1 = labels;
    }
    let mut per_pred_matches: HashMap<usize, Vec<usize>> = HashMap::new();
    for (frame, (gt_labels, pred_labels)) in frames {
        let gt_mask = expected_frames.get(frame)?;
        let pred_mask = predicted_frames.get(frame)?;
        if gt_mask.is_none() && pred_mask.is_none() {
            continue;
        }
        if let (Some(gt), Some(pred)) = (&gt_mask, &pred_mask)
            && gt.extent() != pred.extent()
        {
            return Err(Error::Invalid {
                detail: format!(
                    "frame {frame} has extent {:?} in the truth and {:?} in the prediction",
                    gt.extent(),
                    pred.extent()
                ),
            });
        }
        let gt_areas = match &gt_mask {
            Some(mask) => mask.areas(),
            None => HashMap::new(),
        };
        let pred_areas = match &pred_mask {
            Some(mask) => mask.areas(),
            None => HashMap::new(),
        };
        for label in gt_areas.keys() {
            if !gt_labels.contains(label) {
                return Err(Error::Invalid {
                    detail: format!(
                        "the truth mask of frame {frame} holds the label {label} absent from the track file"
                    ),
                });
            }
        }
        for label in pred_areas.keys() {
            if !pred_labels.contains(label) {
                return Err(Error::Invalid {
                    detail: format!(
                        "the prediction mask of frame {frame} holds the label {label} absent from the track file"
                    ),
                });
            }
        }
        let mut best: HashMap<u32, (u32, u64)> = HashMap::new();
        if let (Some(gt), Some(pred)) = (&gt_mask, &pred_mask) {
            let mut overlaps: HashMap<(u32, u32), u64> = HashMap::new();
            for (&truth, &prediction) in gt.labels().iter().zip(pred.labels()) {
                if truth != 0 && prediction != 0 {
                    *overlaps.entry((truth, prediction)).or_insert(0) += 1;
                }
            }
            for ((truth, prediction), intersection) in overlaps {
                let area = gt_areas[&truth] as f64;
                if intersection as f64 > 0.5 * area {
                    best.entry(truth)
                        .and_modify(|held| {
                            if intersection > held.1 {
                                *held = (prediction, intersection);
                            }
                        })
                        .or_insert((prediction, intersection));
                }
            }
        }
        for (truth_label, (prediction_label, _)) in best {
            let Some(&gt_node) = expected.nodes.get(&(frame, truth_label)) else {
                continue;
            };
            let Some(&pred_node) = predicted.nodes.get(&(frame, prediction_label)) else {
                continue;
            };
            gt_matched.insert(gt_node);
            per_pred_matches.entry(pred_node).or_default().push(gt_node);
        }
    }
    let mut matched_pred = 0u64;
    for (pred_node, gt_nodes) in &per_pred_matches {
        matched_pred += 1;
        if gt_nodes.len() == 1 {
            let gt_node = gt_nodes[0];
            pred_to_gt.insert(*pred_node, gt_node);
            gt_to_pred.insert(gt_node, *pred_node);
        }
    }
    let mut induced_edges = HashSet::new();
    for &edge in &predicted.edges {
        if pred_to_gt.contains_key(&edge.0) && pred_to_gt.contains_key(&edge.1) {
            induced_edges.insert(edge);
        }
    }
    Ok(NodeMatching {
        matched_gt: gt_matched.len() as u64,
        matched_pred,
        pred_to_gt,
        gt_to_pred,
        gt_matched,
        induced_edges,
    })
}

fn accumulate_seg(
    reference: &Mask,
    prediction: Option<&Mask>,
    sum: &mut f64,
    count: &mut u64,
) -> Result<(), Error> {
    if let Some(prediction) = prediction
        && prediction.extent() != reference.extent()
    {
        return Err(Error::Invalid {
            detail: format!(
                "the SEG mask has extent {:?} and the prediction has {:?}",
                reference.extent(),
                prediction.extent()
            ),
        });
    }
    let reference_areas = reference.areas();
    let predicted_areas = match prediction {
        Some(mask) => mask.areas(),
        None => HashMap::new(),
    };
    let mut best: HashMap<u32, (u32, u64)> = HashMap::new();
    if let Some(prediction) = prediction {
        let mut overlaps: HashMap<(u32, u32), u64> = HashMap::new();
        for (&truth, &value) in reference.labels().iter().zip(prediction.labels()) {
            if truth != 0 && value != 0 {
                *overlaps.entry((truth, value)).or_insert(0) += 1;
            }
        }
        for ((truth, value), intersection) in overlaps {
            let area = reference_areas[&truth] as f64;
            if intersection as f64 > 0.5 * area {
                best.entry(truth)
                    .and_modify(|held| {
                        if intersection > held.1 {
                            *held = (value, intersection);
                        }
                    })
                    .or_insert((value, intersection));
            }
        }
    }
    for (truth, area) in &reference_areas {
        *count += 1;
        if let Some((value, intersection)) = best.get(truth) {
            let predicted_area = predicted_areas[value] as f64;
            let union = *area as f64 + predicted_area - *intersection as f64;
            *sum += *intersection as f64 / union;
        }
    }
    Ok(())
}

fn prediction_slice<'a>(
    mask: Option<&'a Mask>,
    slice: Option<u32>,
    frame: u32,
) -> Result<Option<std::borrow::Cow<'a, Mask>>, Error> {
    match (mask, slice) {
        (Some(mask), Some(slice)) => {
            if mask.depth() == 1 {
                if slice != 0 {
                    return Err(Error::Invalid {
                        detail: format!(
                            "the SEG slice {slice} of frame {frame} has no plane in the prediction"
                        ),
                    });
                }
                Ok(Some(std::borrow::Cow::Borrowed(mask)))
            } else if slice < mask.depth() {
                Ok(Some(std::borrow::Cow::Owned(mask.plane(slice))))
            } else {
                Err(Error::Invalid {
                    detail: format!(
                        "the SEG slice {slice} of frame {frame} lies beyond the prediction depth {}",
                        mask.depth()
                    ),
                })
            }
        }
        (Some(mask), None) => Ok(Some(std::borrow::Cow::Borrowed(mask))),
        (None, _) => Ok(None),
    }
}

fn evaluate_seg(predicted: &Sequence, seg_dir: &Path) -> Result<(f64, u64), Error> {
    let annotations = open_seg_annotated(seg_dir, &["man_seg", "seg", "mask"])?;
    let mut sum = 0.0;
    let mut count = 0u64;
    for group in annotations.chunk_by(|left, right| left.frame == right.frame) {
        let frame_index = group[0].frame;
        let frame = predicted.frames.get(frame_index)?;
        for annotation in group {
            let reference = mask::open_single(&annotation.path)?;
            let prepared = prediction_slice(frame.as_ref(), annotation.slice, frame_index)?;
            accumulate_seg(&reference, prepared.as_deref(), &mut sum, &mut count)?;
        }
    }
    Ok(match count {
        0 => (1.0, 0),
        count => (sum / count as f64, count),
    })
}

fn evaluate_seg_from_tracking(
    predicted: &Sequence,
    expected: &Sequence,
) -> Result<(f64, u64), Error> {
    let mut sum = 0.0;
    let mut count = 0u64;
    for frame in expected.frames.frames() {
        let reference = expected.frames.get(frame)?;
        let Some(reference) = reference else {
            continue;
        };
        let prediction = predicted.frames.get(frame)?;
        accumulate_seg(&reference, prediction.as_ref(), &mut sum, &mut count)?;
    }
    Ok(match count {
        0 => (1.0, 0),
        count => (sum / count as f64, count),
    })
}

pub struct SegEvaluation {
    pub seg: f64,
    pub seg_objects: u64,
    pub annotations: u64,
    pub frames: u64,
}

enum SegSource {
    Frames(Frames),
    Stream(crate::mask::MaskSource),
}

impl SegSource {
    fn open(path: &Path, label: Option<&str>) -> Result<Self, Error> {
        if path.is_dir()
            && !["zarr.json", ".zgroup"]
                .iter()
                .any(|name| path.join(name).is_file())
        {
            let prefixed = std::fs::read_dir(path)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .any(|entry| {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    name.starts_with("mask") || name.starts_with("man_track")
                });
            if prefixed {
                return Ok(Self::Frames(Frames::open(path, &["mask", "man_track"])?));
            }
        }
        Ok(Self::Stream(crate::mask::MaskSource::open(
            path, label, None,
        )?))
    }

    fn accumulate_seg(
        &mut self,
        reference: &Mask,
        frame: u32,
        slice: Option<u32>,
        sum: &mut f64,
        count: &mut u64,
    ) -> Result<(), Error> {
        match self {
            Self::Frames(frames) => {
                let predicted = frames.get(frame)?;
                let prepared = prediction_slice(predicted.as_ref(), slice, frame)?;
                accumulate_seg(reference, prepared.as_deref(), sum, count)
            }
            Self::Stream(source) => stream_seg(source, reference, frame, slice, sum, count),
        }
    }
}

fn stream_seg(
    source: &mut crate::mask::MaskSource,
    reference: &Mask,
    frame: u32,
    slice: Option<u32>,
    sum: &mut f64,
    count: &mut u64,
) -> Result<(), Error> {
    if frame >= source.frames() {
        for _ in 0..reference.areas().len() {
            *count += 1;
        }
        return Ok(());
    }
    let extent = source.extent();
    let (layout, offset) = match slice {
        Some(slice) => {
            if extent[2] == 1 {
                if slice != 0 {
                    return Err(Error::Invalid {
                        detail: format!(
                            "the SEG slice {slice} of frame {frame} has no plane in the prediction"
                        ),
                    });
                }
                ([extent[0], extent[1], 1], [0, 0, 0])
            } else if slice < extent[2] {
                ([extent[0], extent[1], 1], [0, 0, slice])
            } else {
                return Err(Error::Invalid {
                    detail: format!(
                        "the SEG slice {slice} of frame {frame} lies beyond the prediction depth {}",
                        extent[2]
                    ),
                });
            }
        }
        None => (extent, [0, 0, 0]),
    };
    if reference.extent() != layout {
        return Err(Error::Invalid {
            detail: format!(
                "the SEG mask has extent {:?} and the prediction has {:?}",
                reference.extent(),
                layout
            ),
        });
    }
    let mut truth_areas: HashMap<u32, u64> = HashMap::new();
    let mut predicted_areas: HashMap<u32, u64> = HashMap::new();
    let mut overlap: HashMap<(u32, u32), u64> = HashMap::new();
    for (origin, size) in crate::segmentation::blocks(layout) {
        let expected = mask_block(reference, origin, size);
        let source_origin = [
            origin[0] + offset[0],
            origin[1] + offset[1],
            origin[2] + offset[2],
        ];
        let predicted = source.read_block(frame, source_origin, size)?;
        for (&truth_label, &predicted_label) in expected.iter().zip(&predicted) {
            if truth_label != 0 {
                *truth_areas.entry(truth_label).or_insert(0) += 1;
            }
            if predicted_label != 0 {
                *predicted_areas.entry(predicted_label).or_insert(0) += 1;
            }
            if truth_label != 0 && predicted_label != 0 {
                *overlap.entry((truth_label, predicted_label)).or_insert(0) += 1;
            }
        }
    }
    let mut best: HashMap<u32, (u32, u64)> = HashMap::new();
    for (&(truth_label, predicted_label), &intersection) in &overlap {
        let area = truth_areas[&truth_label] as f64;
        if intersection as f64 > 0.5 * area {
            best.entry(truth_label)
                .and_modify(|held| {
                    if intersection > held.1 {
                        *held = (predicted_label, intersection);
                    }
                })
                .or_insert((predicted_label, intersection));
        }
    }
    for (truth_label, area) in &truth_areas {
        *count += 1;
        if let Some((predicted_label, intersection)) = best.get(truth_label) {
            let predicted_area = predicted_areas[predicted_label] as f64;
            let union = *area as f64 + predicted_area - *intersection as f64;
            *sum += *intersection as f64 / union;
        }
    }
    Ok(())
}

fn mask_block(mask: &Mask, origin: [u32; 3], size: [u32; 3]) -> Vec<u32> {
    let extent = mask.extent();
    let stride = extent[0] as usize;
    let mut out = Vec::with_capacity(size[0] as usize * size[1] as usize * size[2] as usize);
    for z in origin[2]..origin[2] + size[2] {
        for y in origin[1]..origin[1] + size[1] {
            let start =
                z as usize * extent[1] as usize * stride + y as usize * stride + origin[0] as usize;
            out.extend_from_slice(&mask.labels()[start..start + size[0] as usize]);
        }
    }
    out
}

pub fn evaluate_seg_only(
    prediction: &Path,
    truth: &Path,
    label: Option<&str>,
) -> Result<SegEvaluation, Error> {
    let seg_dir = if truth.join("SEG").is_dir() {
        truth.join("SEG")
    } else {
        truth.to_path_buf()
    };
    let annotations = open_seg_annotated(&seg_dir, &["man_seg", "seg", "mask", "man_track"])?;
    let mut source = SegSource::open(prediction, label)?;
    let mut sum = 0.0;
    let mut count = 0u64;
    let mut frames = std::collections::BTreeSet::new();
    for group in annotations.chunk_by(|left, right| left.frame == right.frame) {
        let frame_index = group[0].frame;
        frames.insert(frame_index);
        for annotation in group {
            let reference = mask::open_single(&annotation.path)?;
            source.accumulate_seg(
                &reference,
                frame_index,
                annotation.slice,
                &mut sum,
                &mut count,
            )?;
        }
    }
    let annotations = annotations.len() as u64;
    let seg = match count {
        0 => 1.0,
        count => sum / count as f64,
    };
    Ok(SegEvaluation {
        seg,
        seg_objects: count,
        annotations,
        frames: frames.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_daughter_parent_link_is_an_intertrack_edge() {
        let rows = [
            TrackRow {
                id: 1,
                start: 0,
                end: 0,
                parent: 0,
            },
            TrackRow {
                id: 2,
                start: 1,
                end: 1,
                parent: 1,
            },
            TrackRow {
                id: 3,
                start: 2,
                end: 3,
                parent: 0,
            },
        ];
        let graph = Graph::build(&rows).unwrap();
        assert_eq!(graph.edges.len(), 2);
        assert_eq!(graph.intertrack.len(), 1);
        let cross = nodes_index(&graph, (0, 1), (1, 2));
        assert!(graph.intertrack.contains(&cross));
    }

    fn nodes_index(graph: &Graph, a: (u32, u32), b: (u32, u32)) -> (usize, usize) {
        (graph.nodes[&a], graph.nodes[&b])
    }
}
