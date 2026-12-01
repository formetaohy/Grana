use std::sync::Arc;

pub const LABEL_LIMIT: usize = 256;

pub const LABEL_IDENTITY: usize = LABEL_LIMIT - 1;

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
    rows: Arc<[Label]>,
}

impl Labels {
    pub fn new(rows: Arc<[Label]>) -> Self {
        assert_eq!(
            rows.len(),
            LABEL_LIMIT,
            "a label table names every label of its channel"
        );
        assert_eq!(
            rows[0],
            Label::hidden(),
            "the background of a label channel carries no object"
        );
        assert_eq!(
            rows[LABEL_IDENTITY],
            Label::new(1.0, false),
            "the last row carries every label beyond the indexed ones and names no object"
        );
        Self { rows }
    }

    pub fn opaque() -> Self {
        let mut rows = vec![Label::new(1.0, false); LABEL_LIMIT];
        rows[0] = Label::hidden();
        Self::new(rows.into())
    }

    pub fn rows(&self) -> &[Label] {
        &self.rows
    }
}
