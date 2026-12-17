use std::sync::Arc;

use grana_geometry::Digest;
use grana_volume::{ChannelInfo, Pyramid};

pub const LABEL_LIMIT: usize = u32::MAX as usize;

pub(crate) const LABEL_ROW_LIMIT: usize = 1 << 16;

pub fn label_span(channel: &ChannelInfo) -> u32 {
    channel
        .labels()
        .map_or(2, |labels| u64::from(labels).saturating_add(2))
        .min(u64::from(u32::MAX)) as u32
}

pub(crate) fn label_capacity(pyramid: &Pyramid) -> usize {
    let spans = pyramid
        .channels()
        .iter()
        .filter(|channel| channel.indexed())
        .map(|channel| (label_span(channel) as usize).clamp(2, LABEL_ROW_LIMIT))
        .sum::<usize>();
    spans.max(1)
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

    fn default_row() -> Self {
        Self {
            alpha: 1.0,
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
    span: u32,
    overrides: Arc<[(u32, Label)]>,
    digest: u64,
}

impl Labels {
    pub fn new(span: u32, rows: Arc<[Label]>) -> Self {
        let width = span as usize;
        assert!(
            width >= 2,
            "a label table names at least background and one label"
        );
        assert_eq!(
            rows.len(),
            width,
            "a label table names every label of its channel"
        );
        assert_eq!(
            rows[0],
            Label::hidden(),
            "the background of a label channel carries no object"
        );
        let default = Label::default_row();
        let overrides = rows
            .iter()
            .enumerate()
            .skip(1)
            .filter_map(|(label, row)| (*row != default).then_some((label as u32, *row)))
            .collect::<Vec<_>>();
        Self::assemble(span, overrides)
    }

    pub fn sparse(span: u32, overrides: impl IntoIterator<Item = (u32, Label)>) -> Self {
        assert!(span >= 2, "a label channel spans at least two entries");
        let default = Label::default_row();
        let mut rows = overrides
            .into_iter()
            .filter(|(label, row)| *label != 0 && *row != default)
            .collect::<Vec<_>>();
        rows.sort_unstable_by_key(|(label, _)| *label);
        for pair in rows.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "a label table names each label at most once"
            );
        }
        Self::assemble(span, rows)
    }

    fn assemble(span: u32, overrides: Vec<(u32, Label)>) -> Self {
        let mut digest = Digest::new();
        digest.mix(u64::from(span));
        for (label, row) in &overrides {
            digest.mix(u64::from(*label));
            digest.real(row.alpha());
            digest.flag(row.selected());
        }
        Self {
            span,
            overrides: overrides.into(),
            digest: digest.finish(),
        }
    }

    pub(crate) fn digest(&self) -> u64 {
        self.digest
    }

    pub fn span(&self) -> u32 {
        self.span
    }

    pub fn overrides(&self) -> &[(u32, Label)] {
        &self.overrides
    }
}
