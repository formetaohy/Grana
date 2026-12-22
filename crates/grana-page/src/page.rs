use std::path::{Path, PathBuf};

use grana_base::fault::Fault;
use grana_chart::Page;

use crate::Format;
use crate::document::{canvas, compose, write_document};
use crate::plate::Plate;
use crate::record::Recorded;

pub fn write_page(page: &Page, path: &Path) -> Result<PathBuf, Fault> {
    let format = Format::of(path).ok_or_else(|| Format::fault(path))?;
    write_document(path, format, &compose(std::slice::from_ref(page))?)
}

pub fn write_report(pages: &[Page], recorded: &[Recorded], path: &Path) -> Result<PathBuf, Fault> {
    write_report_with_pages(pages, &[], &[], recorded, path)
}

pub fn write_report_with_pages(
    pages: &[Page],
    leading: &[grana_graphics::vector::Page],
    extra: &[grana_graphics::vector::Page],
    recorded: &[Recorded],
    path: &Path,
) -> Result<PathBuf, Fault> {
    let format = Format::of(path).ok_or_else(|| Format::fault(path))?;
    let mut document = grana_graphics::vector::Document::new();
    for page in leading {
        document.push(page.clone());
    }
    for page in pages {
        document.push(canvas(page.size(), &page.marks())?);
    }
    for page in extra {
        document.push(page.clone());
    }
    for plate in plates(recorded) {
        document.push(match plate.as_slice() {
            [single] if single.image().is_none() => canvas(single.size(), single.marks())?,
            captured => Plate::of(captured).page(captured)?,
        });
    }
    if document.pages().is_empty() {
        return Err(Fault::NoPage {
            path: path.display().to_string(),
        });
    }
    write_document(path, format, &document)
}

fn plates(recorded: &[Recorded]) -> Vec<Vec<&Recorded>> {
    let mut plates: Vec<(Option<&str>, Vec<&Recorded>)> = Vec::new();
    for entry in recorded {
        match entry.plate() {
            Some(key) => match plates.iter_mut().find(|(held, _)| *held == Some(key)) {
                Some((_, entries)) => entries.push(entry),
                None => plates.push((Some(key), vec![entry])),
            },
            None => plates.push((None, vec![entry])),
        }
    }
    plates.into_iter().map(|(_, entries)| entries).collect()
}
