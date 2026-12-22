use crate::font::Contour;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub red: f32,
    pub green: f32,
    pub blue: f32,
    pub alpha: f32,
}

impl Rgba {
    pub fn new(red: f32, green: f32, blue: f32, alpha: f32) -> Self {
        assert!(
            [red, green, blue, alpha]
                .iter()
                .all(|value| (0.0..=1.0).contains(value)),
            "a vector colour lies in the unit cube"
        );
        Self {
            red,
            green,
            blue,
            alpha,
        }
    }

    pub fn transparent(self) -> bool {
        self.alpha <= 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Fill(Rgba),
    Gradient(Rgba, Rgba),
    Stroke { width: f32, color: Rgba, cap: Cap },
}

impl Paint {
    pub fn visible(self) -> bool {
        match self {
            Self::Fill(color) => !color.transparent(),
            Self::Gradient(top, bottom) => !top.transparent() || !bottom.transparent(),
            Self::Stroke { width, color, .. } => width > 0.0 && !color.transparent(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Rect {
    pub fn new(min: [f32; 2], max: [f32; 2]) -> Self {
        assert!(
            min.iter().chain(&max).all(|value| value.is_finite()),
            "a vector rectangle spans finite points"
        );
        Self { min, max }
    }

    pub fn width(self) -> f32 {
        self.max[0] - self.min[0]
    }

    pub fn height(self) -> f32 {
        self.max[1] - self.min[1]
    }

    pub fn is_empty(self) -> bool {
        self.width() <= 0.0 || self.height() <= 0.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub contours: Vec<Contour>,
    pub paint: Paint,
    pub clip: Option<Rect>,
}

impl Shape {
    pub fn new(contours: Vec<Contour>, paint: Paint) -> Self {
        Self {
            contours,
            paint,
            clip: None,
        }
    }

    pub fn clipped(mut self, clip: Option<Rect>) -> Self {
        self.clip = clip.filter(|rect| !rect.is_empty());
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    size: [u32; 2],
    pixels: Vec<u8>,
}

impl Image {
    pub fn new(size: [u32; 2], pixels: Vec<u8>) -> Self {
        assert!(
            size[0] > 0 && size[1] > 0,
            "a vector image covers at least one pixel"
        );
        assert_eq!(
            pixels.len(),
            size[0] as usize * size[1] as usize * 4,
            "a vector image holds four bytes per pixel"
        );
        Self { size, pixels }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub image: Image,
    pub rect: Rect,
}

impl Picture {
    pub fn new(image: Image, rect: Rect) -> Self {
        assert!(
            !rect.is_empty(),
            "a vector picture covers a positive rectangle"
        );
        Self { image, rect }
    }

    pub fn covering(image: Image) -> Self {
        let [width, height] = image.size();
        Self::new(image, Rect::new([0.0, 0.0], [width as f32, height as f32]))
    }

    pub(crate) fn covers(&self, size: [f32; 2]) -> bool {
        self.rect.min == [0.0, 0.0] && self.rect.max == size
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Picture(Picture),
    Shape(Shape),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    width: f32,
    height: f32,
    items: Vec<Item>,
}

impl Page {
    pub fn new(width: f32, height: f32) -> Self {
        assert!(
            width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0,
            "a vector page spans a positive size"
        );
        Self {
            width,
            height,
            items: Vec::new(),
        }
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn size(&self) -> [f32; 2] {
        [self.width, self.height]
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn shapes(&self) -> impl Iterator<Item = &Shape> {
        self.items.iter().filter_map(|item| match item {
            Item::Shape(shape) => Some(shape),
            Item::Picture(_) => None,
        })
    }

    pub fn push(&mut self, shape: Shape) {
        if shape.contours.is_empty() || !shape.paint.visible() {
            return;
        }
        self.items.push(Item::Shape(shape));
    }

    pub fn push_picture(&mut self, picture: Picture) {
        self.items.push(Item::Picture(picture));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pages: Vec<Page>,
    metadata: Vec<(String, String)>,
}

impl Document {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn of(page: Page) -> Self {
        Self {
            pages: vec![page],
            metadata: Vec::new(),
        }
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    pub fn push(&mut self, page: Page) {
        self.pages.push(page);
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.set_metadata(key, value);
        self
    }

    pub fn set_metadata(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        match self.metadata.iter_mut().find(|(held, _)| *held == key) {
            Some((_, held)) => *held = value,
            None => self.metadata.push((key, value)),
        }
    }

    pub fn metadata(&self) -> &[(String, String)] {
        &self.metadata
    }
}
