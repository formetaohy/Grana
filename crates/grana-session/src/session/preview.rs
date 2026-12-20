use std::collections::HashMap;

use rayon::prelude::*;

use grana_image::{Plate, Source};
use grana_raster::Bitmap;

use crate::task::{Poll, Task};

pub(super) enum Event {
    Thumb { series: usize, bitmap: Bitmap },
    Missing { detail: String },
}

pub(super) struct Previews {
    task: Task<Event>,
    thumbs: HashMap<usize, Bitmap>,
    missing: Option<String>,
    failed: usize,
    closed: bool,
}

impl Previews {
    pub(super) fn start(plate: &Plate, base: &Source) -> Self {
        let size = grana_preview::size(plate.len());
        let sources = plate
            .fields()
            .iter()
            .map(|field| {
                (
                    field.series(),
                    field_source(base, field.series(), field.path()),
                )
            })
            .collect::<Vec<_>>();
        let task = Task::spawn(grana_exec::Role::Read, move |cancel, sink| {
            for batch in sources.chunks(8) {
                if cancel.cancelled() {
                    return;
                }
                let rendered = batch
                    .par_iter()
                    .map(|(series, source)| (*series, grana_preview::thumbnail(source, size)))
                    .collect::<Vec<_>>();
                for (series, outcome) in rendered {
                    if cancel.cancelled() {
                        return;
                    }
                    match outcome {
                        Ok(bitmap) => {
                            sink(Event::Thumb { series, bitmap });
                        }
                        Err(detail) => {
                            sink(Event::Missing { detail });
                        }
                    }
                }
            }
        });
        Self {
            task,
            thumbs: HashMap::new(),
            missing: None,
            failed: 0,
            closed: false,
        }
    }

    pub(super) fn thumbs(&self) -> &HashMap<usize, Bitmap> {
        &self.thumbs
    }

    pub(super) fn done(&self) -> usize {
        self.thumbs.len() + self.failed
    }

    pub(super) fn closed(&self) -> bool {
        self.closed
    }

    pub(super) fn take_missing(&mut self) -> Option<String> {
        self.missing.take()
    }

    pub(super) fn poll(&mut self) -> bool {
        if self.closed {
            return false;
        }
        let mut repaint = false;
        loop {
            match self.task.poll() {
                Poll::Event(Ok(Event::Thumb { series, bitmap })) => {
                    self.thumbs.insert(series, bitmap);
                    repaint = true;
                }
                Poll::Event(Ok(Event::Missing { detail })) => {
                    self.failed += 1;
                    if self.missing.is_none() {
                        self.missing = Some(detail);
                    }
                    repaint = true;
                }
                Poll::Event(Err(fault)) => {
                    self.failed += 1;
                    if self.missing.is_none() {
                        self.missing = Some(fault.describe("the thumbnail").to_string());
                    }
                    repaint = true;
                }
                Poll::Empty => break,
                Poll::Closed => {
                    self.closed = true;
                    break;
                }
            }
        }
        repaint
    }
}

fn field_source(base: &Source, series: usize, group: &str) -> Source {
    let group = group.to_string();
    let selection = base.selection().clone();
    match base {
        Source::File { path, .. } => {
            Source::file_group(path.clone(), series, group).with_selection(selection)
        }
        Source::Remote { url, .. } => {
            Source::remote_group(url.clone(), series, group).with_selection(selection)
        }
    }
}
