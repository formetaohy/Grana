use std::path::Path;

use grana_object::{Link, TrackId, TrackSet};

use crate::error::Error;

pub const NAME: &str = "res_track.txt";

pub fn text(tracks: &TrackSet) -> Result<String, Error> {
    let mut rows = Vec::with_capacity(tracks.len());
    for track in tracks.tracks() {
        let mut parents = tracks.parents(track.id());
        let parent = match (parents.next(), parents.next()) {
            (None, _) => 0,
            (Some(link), None) => match link.kind() {
                Link::Division => link.parent().raw(),
                Link::Gap | Link::Merge => 0,
            },
            (Some(_), Some(_)) => {
                return Err(Error::Unsupported {
                    detail: format!(
                        "the track {} merges two tracks, which the format cannot express",
                        track.id().raw()
                    ),
                });
            }
        };
        rows.push(Row {
            label: track.id(),
            begin: track.start(),
            end: track.end(),
            parent: TrackId::from_raw(parent),
        });
    }
    rows.sort_unstable_by_key(|row| row.label.raw());
    let mut text = String::with_capacity(rows.len() * 16);
    for row in rows {
        text.push_str(&format!(
            "{} {} {} {}\n",
            row.label.raw(),
            row.begin,
            row.end,
            row.parent.map_or(0, TrackId::raw)
        ));
    }
    Ok(text)
}

pub fn write(path: &Path, tracks: &TrackSet) -> Result<(), Error> {
    let text = text(tracks)?;
    grana_file::write(path, text.as_bytes()).map_err(|error| Error::Write {
        detail: format!("`{}`: {error}", path.display()),
    })
}

struct Row {
    label: TrackId,
    begin: u32,
    end: u32,
    parent: Option<TrackId>,
}

#[cfg(test)]
mod tests {
    use super::text;
    use grana_object::{Link, ObjectId, Track, TrackId, TrackLink, TrackNode, TrackSet};

    fn track(id: u32, first: u32, frames: u32) -> Track {
        let nodes = (0..frames)
            .map(|offset| {
                let time = first + offset;
                TrackNode::new(
                    time,
                    ObjectId::new(id * 100 + time + 1),
                    [time as f32, 0.0, 0.0],
                )
            })
            .collect::<Vec<_>>();
        Track::new(TrackId::new(id), nodes)
    }

    #[test]
    fn a_single_track_holds_no_parent() {
        let set = TrackSet::try_with_links(1.0, vec![track(1, 0, 3)], Vec::new())
            .expect("the track set builds");
        assert_eq!(text(&set).expect("the lineage exports"), "1 0 2 0\n");
    }

    #[test]
    fn a_division_names_the_parent_of_both_daughters() {
        let set = TrackSet::try_with_links(
            1.0,
            vec![track(1, 0, 2), track(2, 2, 2), track(3, 2, 2)],
            vec![
                TrackLink::new(TrackId::new(1), TrackId::new(2), Link::Division),
                TrackLink::new(TrackId::new(1), TrackId::new(3), Link::Division),
            ],
        )
        .expect("the lineage builds");
        assert_eq!(
            text(&set).expect("the lineage exports"),
            "1 0 1 0\n2 2 3 1\n3 2 3 1\n"
        );
    }

    #[test]
    fn a_gap_names_no_parent() {
        let set = TrackSet::try_with_links(
            1.0,
            vec![track(1, 0, 2), track(2, 5, 2)],
            vec![TrackLink::new(TrackId::new(1), TrackId::new(2), Link::Gap)],
        )
        .expect("the lineage builds");
        assert_eq!(
            text(&set).expect("the lineage exports"),
            "1 0 1 0\n2 5 6 0\n"
        );
    }

    #[test]
    fn a_merge_is_refused() {
        let set = TrackSet::try_with_links(
            1.0,
            vec![track(1, 0, 2), track(2, 0, 2), track(3, 2, 2)],
            vec![
                TrackLink::new(TrackId::new(1), TrackId::new(3), Link::Merge),
                TrackLink::new(TrackId::new(2), TrackId::new(3), Link::Merge),
            ],
        )
        .expect("the lineage builds");
        let error = text(&set).expect_err("a merge cannot enter the format");
        assert!(error.to_string().contains("merge"), "{error}");
    }
}
