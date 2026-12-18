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
