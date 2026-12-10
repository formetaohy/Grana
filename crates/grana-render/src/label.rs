use std::sync::Arc;

use grana_geometry::Digest;
use grana_volume::{ChannelInfo, Pyramid};

pub const LABEL_LIMIT: usize = 65537;

pub fn label_span(channel: &ChannelInfo) -> u32 {
    channel
        .labels()
        .map_or(2, |labels| u64::from(labels).saturating_add(2))
        .min(LABEL_LIMIT as u64) as u32
}

pub(crate) fn label_capacity(pyramid: &Pyramid) -> usize {
    let spans = pyramid
        .channels()
        .iter()
        .map(|channel| label_span(channel) as usize)
        .sum::<usize>();
    spans.max(2)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Label {
    alpha: f32,
    selected: bool,
}

impl Label {
    pub fn new(alpha: f32, selected: bool) -> Self {
        assert!(
            (0.0..=1.0).contains(&alpha),
            "a label opacity lies in the unit interval"
        );
        Self { alpha, selected }
    }

    pub fn hidden() -> Self {
        Self {
            alpha: 0.0,
            selected: false,
        }
    }

    pub fn alpha(self) -> f32 {
        self.alpha
    }

    pub fn selected(self) -> bool {
        self.selected
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Labels {
    span: usize,
    rows: Arc<[Label]>,
    digest: u64,
}

impl Labels {
    pub fn new(span: u32, rows: Arc<[Label]>) -> Self {
        let span = span as usize;
        assert!(
            (2..=LABEL_LIMIT).contains(&span),
            "a label table spans between two and {LABEL_LIMIT} labels"
        );
        assert_eq!(
            rows.len(),
            span,
            "a label table names every label of its channel"
        );
        assert_eq!(
            rows[0],
            Label::hidden(),
            "the background of a label channel carries no object"
        );
        let mut digest = Digest::new();
        for label in rows.iter() {
            digest.real(label.alpha());
            digest.flag(label.selected());
        }
        Self {
            span,
            rows,
            digest: digest.finish(),
        }
    }

    pub(crate) fn digest(&self) -> u64 {
        self.digest
    }

    pub fn span(&self) -> u32 {
        self.span as u32
    }

    pub fn rows(&self) -> &[Label] {
        &self.rows
    }
}
