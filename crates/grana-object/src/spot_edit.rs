use grana_base::fault::Fault;

use crate::ObjectAnchor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotEditKind {
    Add,
    Move,
    Resize,
}

impl SpotEditKind {
    pub const ALL: [Self; 3] = [Self::Add, Self::Move, Self::Resize];

    pub fn index(self) -> usize {
        match self {
            Self::Add => 0,
            Self::Move => 1,
            Self::Resize => 2,
        }
    }

    pub fn parse(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }

    pub fn verb(self) -> &'static str {
        match self {
            Self::Add => "addition",
            Self::Move => "move",
            Self::Resize => "resize",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpotEdit {
    frame: u32,
    kind: SpotEditKind,
    object: Option<ObjectAnchor>,
    center: Option<[f32; 3]>,
    radius: Option<f32>,
}

impl SpotEdit {
    pub fn add(frame: u32, center: [f32; 3], radius: f32) -> Self {
        Self::new(frame, SpotEditKind::Add, None, Some(center), Some(radius))
            .expect("a spot addition names a finite center and a positive radius")
    }

    pub fn move_to(frame: u32, object: ObjectAnchor, center: [f32; 3]) -> Self {
        Self::new(frame, SpotEditKind::Move, Some(object), Some(center), None)
            .expect("a spot move names a finite center")
    }

    pub fn resize(frame: u32, object: ObjectAnchor, radius: f32) -> Self {
        Self::new(
            frame,
            SpotEditKind::Resize,
            Some(object),
            None,
            Some(radius),
        )
        .expect("a spot resize names a positive radius")
    }

    pub fn restored(
        frame: u32,
        kind: SpotEditKind,
        object: Option<ObjectAnchor>,
        center: Option<[f32; 3]>,
        radius: Option<f32>,
    ) -> Result<Self, Fault> {
        Self::new(frame, kind, object, center, radius)
    }

    fn new(
        frame: u32,
        kind: SpotEditKind,
        object: Option<ObjectAnchor>,
        center: Option<[f32; 3]>,
        radius: Option<f32>,
    ) -> Result<Self, Fault> {
        let invalid = || Fault::SpotEditValue {
            verb: kind.verb().to_string(),
        };
        let positive =
            |radius: Option<f32>| radius.is_some_and(|radius| radius.is_finite() && radius > 0.0);
        let located = |center: Option<[f32; 3]>| {
            center.is_some_and(|center| center.iter().all(|value| value.is_finite()))
        };
        match kind {
            SpotEditKind::Add => {
                if object.is_some() || !located(center) || !positive(radius) {
                    return Err(invalid());
                }
            }
            SpotEditKind::Move => {
                if object.is_none() || !located(center) || radius.is_some() {
                    return Err(invalid());
                }
            }
            SpotEditKind::Resize => {
                if object.is_none() || center.is_some() || !positive(radius) {
                    return Err(invalid());
                }
            }
        }
        Ok(Self {
            frame,
            kind,
            object,
            center,
            radius,
        })
    }

    pub fn frame(&self) -> u32 {
        self.frame
    }

    pub fn kind(&self) -> SpotEditKind {
        self.kind
    }

    pub fn object(&self) -> Option<ObjectAnchor> {
        self.object
    }

    pub fn center(&self) -> Option<[f32; 3]> {
        self.center
    }

    pub fn radius(&self) -> Option<f32> {
        self.radius
    }
}
