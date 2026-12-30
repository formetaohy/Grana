use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::error::Error;
use crate::geff::Axes;
use crate::graph::{Kind, Objects, Shape};
use crate::lineage::{Detection, Edge, Lineage};

const VERSION: &str = "7.0.0";
const KIND: Kind = Kind::Points;
const MINIMUM_RADIUS: f32 = 1.0e-3;

pub fn kind(path: &Path) -> Result<Kind, Error> {
    let mut reader = open(path)?;
    let mut buffer = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buffer)
            .map_err(|error| malformed(path, error))?
        {
            Event::Start(start) | Event::Empty(start) => {
                if start.name().as_ref() == b"TrackMate" {
                    return Ok(KIND);
                }
                return Err(Error::Format {
                    detail: format!(
                        "{} is rooted at {} instead of TrackMate",
                        path.display(),
                        String::from_utf8_lossy(start.name().as_ref())
                    ),
                });
            }
            Event::Eof => {
                return Err(Error::Format {
                    detail: format!("{} holds no TrackMate element", path.display()),
                });
            }
            _ => {}
        }
        buffer.clear();
    }
}

pub fn related_paths(path: &Path) -> Result<Vec<String>, Error> {
    kind(path)?;
    Ok(Vec::new())
}

pub fn read(path: &Path, fallback: [f32; 3], extent: Option<[u32; 3]>) -> Result<Lineage, Error> {
    read_objects(path, fallback, extent).map(|(lineage, _)| lineage)
}

pub fn read_objects(
    path: &Path,
    fallback: [f32; 3],
    extent: Option<[u32; 3]>,
) -> Result<(Lineage, Objects), Error> {
    assert!(
        fallback
            .iter()
            .all(|value| value.is_finite() && *value > 0.0),
        "a TrackMate track file names a positive fallback spacing"
    );
    let mut reader = open(path)?;
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut root = false;
    let mut pixel_units = false;
    let mut seconds_units = false;
    let mut interval_s = 1.0f32;
    let mut in_spots = false;
    let mut frame = None;
    let mut spots = Vec::new();
    let mut edges = Vec::new();
    let mut ids = HashSet::new();
    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|error| malformed(path, error))?;
        match event {
            Event::Start(start) => {
                let name = start.name();
                match name.as_ref() {
                    b"TrackMate" => root = true,
                    b"Model" => {
                        pixel_units = attribute(&start, b"spatialunits", path)?
                            .is_some_and(|units| units.to_ascii_lowercase().contains("pixel"));
                        seconds_units = attribute(&start, b"timeunits", path)?
                            .is_some_and(|units| !units.eq_ignore_ascii_case("frame"));
                    }
                    b"ImageData" => {
                        interval_s = number(&start, b"timeinterval", path, Some(1.0))?
                            .max(f32::MIN_POSITIVE);
                    }
                    b"AllSpots" => in_spots = true,
                    b"SpotsInFrame" => {
                        frame = Some(parse_u32(&start, b"frame", path)?);
                    }
                    b"Spot" if in_spots => {
                        let spot = parse_spot(&start, frame, fallback, path)?;
                        if !ids.insert(spot.id) {
                            return Err(Error::Format {
                                detail: format!("the TrackMate spot {} appears twice", spot.id),
                            });
                        }
                        spots.push(spot);
                    }
                    b"Edge" => {
                        if let Some(edge) = parse_edge(&start, path)? {
                            edges.push(edge);
                        }
                    }
                    _ => {}
                }
            }
            Event::Empty(start) => {
                let name = start.name();
                match name.as_ref() {
                    b"TrackMate" => root = true,
                    b"Model" => {
                        pixel_units = attribute(&start, b"spatialunits", path)?
                            .is_some_and(|units| units.to_ascii_lowercase().contains("pixel"));
                        seconds_units = attribute(&start, b"timeunits", path)?
                            .is_some_and(|units| !units.eq_ignore_ascii_case("frame"));
                    }
                    b"ImageData" => {
                        interval_s = number(&start, b"timeinterval", path, Some(1.0))?
                            .max(f32::MIN_POSITIVE);
                    }
                    b"Spot" if in_spots => {
                        let spot = parse_spot(&start, frame, fallback, path)?;
                        if !ids.insert(spot.id) {
                            return Err(Error::Format {
                                detail: format!("the TrackMate spot {} appears twice", spot.id),
                            });
                        }
                        spots.push(spot);
                    }
                    b"Edge" => {
                        if let Some(edge) = parse_edge(&start, path)? {
                            edges.push(edge);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(end) => match end.name().as_ref() {
                b"AllSpots" => {
                    in_spots = false;
                    frame = None;
                }
                b"SpotsInFrame" => frame = None,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if !root {
        return Err(Error::Format {
            detail: format!("{} holds no TrackMate element", path.display()),
        });
    }
    if pixel_units && extent.is_none() {
        return Err(Error::Format {
            detail: "pixel coordinates need the image extent to place spots".to_string(),
        });
    }
    let scale = |position: [f32; 3]| -> [f32; 3] {
        if pixel_units {
            let extent = extent.expect("pixel units require an image extent");
            std::array::from_fn(|axis| {
                (position[axis] + 0.5 - 0.5 * extent[axis] as f32) * fallback[axis]
            })
        } else {
            position
        }
    };
    let radius_scale = if pixel_units {
        fallback[0].min(fallback[1])
    } else {
        1.0
    };
    let divisor = if seconds_units { interval_s } else { 1.0 };
    let time_of = |spot: &Spot| -> u32 {
        spot.frame
            .unwrap_or_else(|| (spot.position_t / divisor).max(0.0).round() as u32)
    };
    let visible = spots
        .iter()
        .filter(|spot| spot.visible)
        .map(|spot| spot.id)
        .collect::<HashSet<_>>();
    if visible.is_empty() {
        return Err(Error::Format {
            detail: format!("{} holds no visible TrackMate spot", path.display()),
        });
    }
    let mut detections = Vec::with_capacity(visible.len());
    let mut order = spots.iter().filter(|spot| spot.visible).collect::<Vec<_>>();
    order.sort_by_key(|spot| (time_of(spot), spot.id));
    for spot in order {
        let position = scale(spot.position);
        if !position.iter().all(|value| value.is_finite()) {
            return Err(Error::Format {
                detail: format!("the TrackMate spot {} lies outside finite space", spot.id),
            });
        }
        let radius = (spot.radius * radius_scale).max(MINIMUM_RADIUS);
        detections.push(Detection::new(
            spot.id,
            time_of(spot),
            position,
            [radius; 3],
            spot.quality,
        ));
    }
    let mut seen = HashSet::with_capacity(edges.len());
    let edges = edges
        .into_iter()
        .filter(|edge| visible.contains(&edge.0) && visible.contains(&edge.1))
        .filter(|edge| seen.insert(*edge))
        .map(|(source, target)| Edge::new(source, target))
        .collect::<Vec<_>>();
    let lineage = Lineage::new(detections, edges).map_err(|error| Error::Format {
        detail: error.to_string(),
    })?;
    let objects = Objects::new(
        KIND,
        vec![Shape::Point; lineage.len()],
        Vec::new(),
        None,
        Vec::new(),
    );
    Ok((lineage, objects))
}

pub fn write(path: &Path, lineage: &Lineage, axes: &Axes) -> Result<(), Error> {
    if lineage.is_empty() {
        return Err(Error::Graph {
            detail: "the graph carries no spot".to_string(),
        });
    }
    let mut text = String::with_capacity(lineage.len() * 128);
    text.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    text.push_str(&format!("<TrackMate version=\"{VERSION}\">\n"));
    text.push_str("<Model spatialunits=\"um\" timeunits=\"sec\">\n");
    text.push_str(&declarations());
    text.push_str(&format!("  <AllSpots nspots=\"{}\">\n", lineage.len()));
    let detections = lineage.detections();
    let mut index = 0usize;
    while index < detections.len() {
        let time = detections[index].time();
        text.push_str(&format!("    <SpotsInFrame frame=\"{time}\">\n"));
        while index < detections.len() && detections[index].time() == time {
            let detection = &detections[index];
            let [x, y, z] = detection.position();
            let radius = detection.radii().into_iter().fold(0.0f32, f32::max);
            text.push_str(&format!(
                "      <Spot ID=\"{}\" name=\"ID{}\" QUALITY=\"{}\" FRAME=\"{time}\" POSITION_T=\"{:.6}\" POSITION_X=\"{x}\" POSITION_Y=\"{y}\" POSITION_Z=\"{z}\" RADIUS=\"{radius}\" VISIBILITY=\"1\" />\n",
                detection.id(),
                detection.id(),
                detection.quality(),
                time as f32 * axes.interval,
            ));
            index += 1;
        }
        text.push_str("    </SpotsInFrame>\n");
    }
    text.push_str("  </AllSpots>\n");
    let tracks = segments(lineage);
    let slots = lineage
        .detections()
        .iter()
        .enumerate()
        .map(|(slot, detection)| (detection.id(), slot))
        .collect::<HashMap<_, _>>();
    let edges = lineage.edges();
    text.push_str("  <AllTracks>\n");
    for (ordinal, track) in tracks.iter().enumerate() {
        let track_id = ordinal + 1;
        let first = &edges[*track.edges.first().expect("a track segment holds an edge")];
        let last = &edges[*track.edges.last().expect("a track segment holds an edge")];
        let gaps = track
            .edges
            .iter()
            .filter(|index| {
                let edge = &edges[**index];
                detections[slots[&edge.target()]].time()
                    > detections[slots[&edge.source()]].time() + 1
            })
            .count();
        let start_s = detections[slots[&first.source()]].time() as f32 * axes.interval;
        let stop_s = detections[slots[&last.target()]].time() as f32 * axes.interval;
        text.push_str(&format!(
            "    <Track TRACK_ID=\"{track_id}\" name=\"Track {track_id}\" NUMBER_SPOTS=\"{}\" NUMBER_GAPS=\"{gaps}\" TRACK_START=\"{start_s:.6}\" TRACK_STOP=\"{stop_s:.6}\">\n",
            track.edges.len() + 1,
        ));
        for index in &track.edges {
            let edge = &edges[*index];
            let source = detections[slots[&edge.source()]].position();
            let target = detections[slots[&edge.target()]].position();
            let cost = (0..3)
                .map(|axis| (target[axis] - source[axis]).powi(2))
                .sum::<f32>();
            text.push_str(&format!(
                "      <Edge SPOT_SOURCE_ID=\"{}\" SPOT_TARGET_ID=\"{}\" LINK_COST=\"{cost:.4}\" />\n",
                edge.source(),
                edge.target(),
            ));
        }
        text.push_str("    </Track>\n");
    }
    text.push_str("  </AllTracks>\n");
    text.push_str("  <FilteredTracks>\n");
    for track_id in 1..=tracks.len() {
        text.push_str(&format!("    <TrackID TRACK_ID=\"{track_id}\" />\n"));
    }
    text.push_str("  </FilteredTracks>\n");
    text.push_str("</Model>\n");
    text.push_str(&settings(axes));
    text.push_str("</TrackMate>\n");
    grana_file::write(path, text.as_bytes()).map_err(|error| Error::Write {
        detail: format!("{}: {error}", path.display()),
    })
}

fn open(path: &Path) -> Result<Reader<BufReader<File>>, Error> {
    let file = File::open(path).map_err(|error| Error::Read {
        detail: format!("{}: {error}", path.display()),
    })?;
    Ok(Reader::from_reader(BufReader::new(file)))
}

fn malformed(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::Format {
        detail: format!(
            "{} is not a valid TrackMate XML file: {error}",
            path.display()
        ),
    }
}

fn attribute(start: &BytesStart, name: &[u8], path: &Path) -> Result<Option<String>, Error> {
    for held in start.attributes() {
        let held = held.map_err(|error| malformed(path, error))?;
        if held.key.local_name().as_ref() == name {
            let value = held
                .normalized_value(Default::default())
                .map_err(|error| malformed(path, error))?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}

fn number(
    start: &BytesStart,
    name: &[u8],
    path: &Path,
    default: Option<f32>,
) -> Result<f32, Error> {
    match attribute(start, name, path)? {
        Some(text) => text.parse::<f32>().map_err(|error| Error::Format {
            detail: format!(
                "the TrackMate attribute {} is not a number: {error}",
                String::from_utf8_lossy(name)
            ),
        }),
        None => default.ok_or_else(|| Error::Format {
            detail: format!(
                "a TrackMate spot names no {} attribute",
                String::from_utf8_lossy(name)
            ),
        }),
    }
}

fn parse_u32(start: &BytesStart, name: &[u8], path: &Path) -> Result<u32, Error> {
    let Some(text) = attribute(start, name, path)? else {
        return Err(Error::Format {
            detail: format!(
                "a TrackMate element names no {} attribute",
                String::from_utf8_lossy(name)
            ),
        });
    };
    text.parse::<u32>().map_err(|error| Error::Format {
        detail: format!(
            "the TrackMate attribute {} is not an unsigned integer: {error}",
            String::from_utf8_lossy(name)
        ),
    })
}

fn parse_spot(
    start: &BytesStart,
    frame: Option<u32>,
    fallback: [f32; 3],
    path: &Path,
) -> Result<Spot, Error> {
    let id_text = attribute(start, b"ID", path)?.ok_or_else(|| Error::Format {
        detail: "a TrackMate spot names no ID".to_string(),
    })?;
    let id = id_text.parse::<i64>().map_err(|error| Error::Format {
        detail: format!("the TrackMate spot ID is not an integer: {error}"),
    })? as u64;
    let frame_value = match attribute(start, b"FRAME", path)? {
        Some(text) => Some(parse_frame(&text)?),
        None => frame,
    };
    let position_t = number(
        start,
        b"POSITION_T",
        path,
        frame_value.map(|value| value as f32),
    )?;
    if !position_t.is_finite() || position_t < 0.0 {
        return Err(Error::Format {
            detail: format!("the TrackMate spot {id} has an invalid frame"),
        });
    }
    let position = [
        number(start, b"POSITION_X", path, None)?,
        number(start, b"POSITION_Y", path, None)?,
        number(start, b"POSITION_Z", path, Some(0.0))?,
    ];
    if position.iter().any(|value| !value.is_finite()) {
        return Err(Error::Format {
            detail: format!("the TrackMate spot {id} lies outside finite space"),
        });
    }
    let minimum = fallback[0]
        .min(fallback[1])
        .min(fallback[2])
        .max(MINIMUM_RADIUS);
    let radius = number(start, b"RADIUS", path, Some(0.5 * minimum))?;
    if !radius.is_finite() || radius <= 0.0 {
        return Err(Error::Format {
            detail: format!("the TrackMate spot {id} has a non-positive radius"),
        });
    }
    let quality = number(start, b"QUALITY", path, Some(0.0))?;
    if !quality.is_finite() {
        return Err(Error::Format {
            detail: format!("the TrackMate spot {id} carries a non-finite quality"),
        });
    }
    let visible = match attribute(start, b"VISIBILITY", path)? {
        Some(text) => !matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "0" | "0.0" | "false" | "no"
        ),
        None => true,
    };
    Ok(Spot {
        id,
        frame: frame_value,
        position_t,
        position,
        radius,
        quality,
        visible,
    })
}

fn parse_frame(text: &str) -> Result<u32, Error> {
    let trimmed = text.trim();
    if let Ok(frame) = trimmed.parse::<u32>() {
        return Ok(frame);
    }
    let value = trimmed.parse::<f64>().map_err(|error| Error::Format {
        detail: format!("a TrackMate frame is not a number: {error}"),
    })?;
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
        return Err(Error::Format {
            detail: "a TrackMate frame lies outside its range".to_string(),
        });
    }
    Ok(value.round() as u32)
}

fn parse_edge(start: &BytesStart, path: &Path) -> Result<Option<(u64, u64)>, Error> {
    let source = attribute(start, b"SPOT_SOURCE_ID", path)?;
    let target = attribute(start, b"SPOT_TARGET_ID", path)?;
    let (Some(source), Some(target)) = (source, target) else {
        return Ok(None);
    };
    let parse = |text: String, name: &str| -> Result<u64, Error> {
        text.parse::<i64>()
            .map(|value| value as u64)
            .map_err(|error| Error::Format {
                detail: format!("the TrackMate {name} is not an integer: {error}"),
            })
    };
    Ok(Some((
        parse(source, "source spot ID")?,
        parse(target, "target spot ID")?,
    )))
}

struct Spot {
    id: u64,
    frame: Option<u32>,
    position_t: f32,
    position: [f32; 3],
    radius: f32,
    quality: f32,
    visible: bool,
}

struct Segment {
    edges: Vec<usize>,
}

fn segments(lineage: &Lineage) -> Vec<Segment> {
    let edges = lineage.edges();
    if edges.is_empty() {
        return Vec::new();
    }
    let mut incoming = HashMap::<u64, Vec<usize>>::new();
    let mut outgoing = HashMap::<u64, Vec<usize>>::new();
    for (index, edge) in edges.iter().enumerate() {
        incoming.entry(edge.target()).or_default().push(index);
        outgoing.entry(edge.source()).or_default().push(index);
    }
    let mut visited = vec![false; edges.len()];
    let mut segments = Vec::new();
    let mut starts = (0..edges.len())
        .filter(|index| {
            let source = edges[*index].source();
            incoming.get(&source).map_or(0, Vec::len) != 1
                || outgoing.get(&source).map_or(0, Vec::len) != 1
        })
        .collect::<Vec<_>>();
    starts.sort_unstable();
    for start in starts.into_iter().chain(0..edges.len()) {
        if visited[start] {
            continue;
        }
        let mut chain = Vec::new();
        let mut current = start;
        loop {
            if visited[current] {
                break;
            }
            visited[current] = true;
            chain.push(current);
            let last = edges[current].target();
            let targets = outgoing.get(&last).map_or(&[][..], Vec::as_slice);
            let sources = incoming.get(&last).map_or(&[][..], Vec::as_slice);
            if sources.len() == 1 && targets.len() == 1 && !visited[targets[0]] {
                current = targets[0];
            } else {
                break;
            }
        }
        segments.push(Segment { edges: chain });
    }
    segments
}

fn declarations() -> String {
    [
        "  <FeatureDeclarations>\n",
        "    <SpotFeatures>\n",
        "      <Feature feature=\"QUALITY\" name=\"Quality\" shortname=\"Quality\" dimension=\"QUALITY\" isint=\"false\" />\n",
        "      <Feature feature=\"POSITION_X\" name=\"X\" shortname=\"X\" dimension=\"POSITION\" isint=\"false\" />\n",
        "      <Feature feature=\"POSITION_Y\" name=\"Y\" shortname=\"Y\" dimension=\"POSITION\" isint=\"false\" />\n",
        "      <Feature feature=\"POSITION_Z\" name=\"Z\" shortname=\"Z\" dimension=\"POSITION\" isint=\"false\" />\n",
        "      <Feature feature=\"POSITION_T\" name=\"T\" shortname=\"T\" dimension=\"TIME\" isint=\"false\" />\n",
        "      <Feature feature=\"FRAME\" name=\"Frame\" shortname=\"Frame\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"RADIUS\" name=\"Radius\" shortname=\"R\" dimension=\"LENGTH\" isint=\"false\" />\n",
        "      <Feature feature=\"VISIBILITY\" name=\"Visibility\" shortname=\"Visibility\" dimension=\"NONE\" isint=\"true\" />\n",
        "    </SpotFeatures>\n",
        "    <EdgeFeatures>\n",
        "      <Feature feature=\"SPOT_SOURCE_ID\" name=\"Source spot ID\" shortname=\"Source ID\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"SPOT_TARGET_ID\" name=\"Target spot ID\" shortname=\"Target ID\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"LINK_COST\" name=\"Edge cost\" shortname=\"Cost\" dimension=\"COST\" isint=\"false\" />\n",
        "    </EdgeFeatures>\n",
        "    <TrackFeatures>\n",
        "      <Feature feature=\"TRACK_ID\" name=\"Track ID\" shortname=\"ID\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"NUMBER_SPOTS\" name=\"Number of spots in track\" shortname=\"N spots\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"NUMBER_GAPS\" name=\"Number of gaps\" shortname=\"N gaps\" dimension=\"NONE\" isint=\"true\" />\n",
        "      <Feature feature=\"TRACK_START\" name=\"Track start\" shortname=\"Track start\" dimension=\"TIME\" isint=\"false\" />\n",
        "      <Feature feature=\"TRACK_STOP\" name=\"Track stop\" shortname=\"Track stop\" dimension=\"TIME\" isint=\"false\" />\n",
        "    </TrackFeatures>\n",
        "  </FeatureDeclarations>\n",
    ]
    .concat()
}

fn settings(axes: &Axes) -> String {
    format!(
        "  <Settings>\n    <ImageData filename=\"\" folder=\"\" width=\"1\" height=\"1\" nslices=\"1\" nframes=\"1\" pixelwidth=\"{}\" pixelheight=\"{}\" voxeldepth=\"{}\" timeinterval=\"{}\" />\n    <BasicSettings xstart=\"0\" xend=\"0\" ystart=\"0\" yend=\"0\" zstart=\"0\" zend=\"0\" tstart=\"0\" tend=\"0\" />\n    <InitialSpotFilter feature=\"QUALITY\" value=\"0\" isabove=\"true\" />\n    <SpotFilterCollection />\n    <TrackFilterCollection />\n    <AnalyzerCollection>\n      <SpotAnalyzers />\n      <EdgeAnalyzers />\n      <TrackAnalyzers />\n    </AnalyzerCollection>\n  </Settings>\n",
        axes.spacing[0], axes.spacing[1], axes.spacing[2], axes.interval,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("grana-trackmate-{}-{name}.xml", std::process::id()))
    }

    #[test]
    fn reads_trackmate_spots_divisions_and_pixel_units() {
        let path = temporary("read");
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<TrackMate version="7.8.0" filetype="Spot">
  <Model spatialunits="pixel" timeunits="frame">
    <AllSpots nspots="5">
      <SpotsInFrame frame="0">
        <Spot ID="1" name="a" QUALITY="5" FRAME="0" POSITION_T="0" POSITION_X="10" POSITION_Y="20" POSITION_Z="2" RADIUS="2" VISIBILITY="1" />
        <Spot ID="2" name="hidden" QUALITY="1" FRAME="0" POSITION_T="0" POSITION_X="1" POSITION_Y="1" POSITION_Z="0" RADIUS="1" VISIBILITY="0" />
      </SpotsInFrame>
      <SpotsInFrame frame="1">
        <Spot ID="3" name="b" QUALITY="6" FRAME="1" POSITION_T="1" POSITION_X="12" POSITION_Y="20" POSITION_Z="2" RADIUS="2" VISIBILITY="1" />
      </SpotsInFrame>
      <SpotsInFrame frame="2">
        <Spot ID="4" name="c" QUALITY="7" FRAME="2" POSITION_T="2" POSITION_X="14" POSITION_Y="20" POSITION_Z="2" RADIUS="2" VISIBILITY="1" />
        <Spot ID="5" name="d" QUALITY="8" FRAME="2" POSITION_T="2" POSITION_X="12" POSITION_Y="24" POSITION_Z="2" RADIUS="2" VISIBILITY="1" />
      </SpotsInFrame>
    </AllSpots>
    <AllTracks>
      <Track TRACK_ID="1" name="mother"><Edge SPOT_SOURCE_ID="1" SPOT_TARGET_ID="3" /></Track>
      <Track TRACK_ID="2" name="daughter"><Edge SPOT_SOURCE_ID="3" SPOT_TARGET_ID="4" /></Track>
      <Track TRACK_ID="3" name="daughter"><Edge SPOT_SOURCE_ID="3" SPOT_TARGET_ID="5" /></Track>
    </AllTracks>
    <FilteredTracks><TrackID TRACK_ID="1" /></FilteredTracks>
  </Model>
</TrackMate>"#;
        grana_file::write(&path, xml.as_bytes()).expect("the fixture is written");
        let (lineage, objects) =
            read_objects(&path, [0.5, 0.25, 1.0], Some([20, 40, 4])).expect("the fixture reads");
        let _ = std::fs::remove_file(&path);
        assert_eq!(objects.kind(), Kind::Points);
        assert_eq!(lineage.len(), 4);
        let first = &lineage.detections()[0];
        assert_eq!(first.id(), 1);
        assert_eq!(first.position(), [0.25, 0.125, 0.5]);
        assert_eq!(first.radii(), [0.5; 3]);
        assert_eq!(first.time(), 0);
        assert_eq!(lineage.edges().len(), 3);
        let tracks = lineage.tracks(1.0).expect("the lineage links its tracks");
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks.divisions(), 1);
    }

    #[test]
    fn writes_trackmate_spots_tracks_and_visible_ids() {
        let path = temporary("write");
        let lineage = Lineage::new(
            vec![
                Detection::new(10, 0, [1.0, 2.0, 3.0], [0.4, 0.4, 0.4], 7.0),
                Detection::new(11, 1, [1.5, 2.0, 3.0], [0.4, 0.4, 0.4], 8.0),
                Detection::new(20, 1, [5.0, 6.0, 7.0], [0.6, 0.6, 0.6], 9.0),
                Detection::new(21, 2, [1.2, 2.0, 3.0], [0.4, 0.4, 0.4], 8.5),
                Detection::new(22, 2, [1.8, 2.0, 3.0], [0.4, 0.4, 0.4], 8.5),
            ],
            vec![Edge::new(10, 11), Edge::new(11, 21), Edge::new(11, 22)],
        )
        .expect("the lineage is valid");
        let axes = Axes::new([0.2, 0.3, 0.5], 2.0);
        write(&path, &lineage, &axes).expect("the graph is written");
        let text = std::fs::read_to_string(&path).expect("the graph is readable");
        let (back, objects) =
            read_objects(&path, [0.2, 0.3, 0.5], None).expect("the graph reads back");
        let _ = std::fs::remove_file(&path);
        assert_eq!(objects.kind(), Kind::Points);
        assert_eq!(back.len(), 5);
        assert_eq!(back.edges().len(), 3);
        assert_eq!(back.detections(), lineage.detections());
        assert_eq!(back.edges(), lineage.edges());
        assert_eq!(back.tracks(2.0).unwrap().divisions(), 1);
        assert!(text.contains("<Track TRACK_ID=\"1\""));
        assert!(text.contains("<Track TRACK_ID=\"3\""));
        assert!(text.contains("<FilteredTracks>"));
        assert!(text.contains("<TrackID TRACK_ID=\"3\" />"));
    }
}
