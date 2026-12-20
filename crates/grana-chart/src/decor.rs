use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gates {
    pub x: Option<(f32, f32)>,
    pub y: Option<(f32, f32)>,
    pub x_categories: Option<Arc<[bool]>>,
    pub y_categories: Option<Arc<[bool]>>,
}

impl Gates {
    pub fn category_x(&self, index: usize) -> Option<bool> {
        self.x_categories
            .as_ref()
            .and_then(|flags| flags.get(index).copied())
    }

    pub fn category_y(&self, index: usize) -> Option<bool> {
        self.y_categories
            .as_ref()
            .and_then(|flags| flags.get(index).copied())
    }
}

#[derive(Clone, Debug, Default)]
pub struct Decor {
    pub gates: Gates,
}
