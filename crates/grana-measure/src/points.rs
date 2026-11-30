use std::fmt;
use std::sync::Arc;

use grana_object::{IntensityTable, ObjectIds};

pub struct Points {
    positions: Arc<[[f32; 3]]>,
    ids: ObjectIds,
    intensities: IntensityTable,
}

impl fmt::Debug for Points {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Points")
            .field("count", &self.positions.len())
            .finish_non_exhaustive()
    }
}

impl Points {
    pub fn new(positions: Arc<[[f32; 3]]>, intensities: IntensityTable) -> Self {
        assert_eq!(
            intensities.objects(),
            positions.len(),
            "every measurement point measures every channel"
        );
        let ids = ObjectIds::placeholder(positions.len());
        Self {
            positions,
            ids,
            intensities,
        }
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    pub fn position(&self, object: usize) -> [f32; 3] {
        self.positions[object]
    }

    pub fn ids(&self) -> &ObjectIds {
        &self.ids
    }

    pub fn intensities(&self) -> &IntensityTable {
        &self.intensities
    }
}
