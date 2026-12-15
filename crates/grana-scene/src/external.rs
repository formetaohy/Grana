use grana_measure::Unit;
use grana_object::ObjectId;

#[derive(Clone, Debug, PartialEq)]
pub struct ExternalColumn {
    label: String,
    key: String,
    unit: Unit,
    values: Vec<(ObjectId, f64)>,
}

impl ExternalColumn {
    pub fn new(
        label: impl Into<String>,
        key: impl Into<String>,
        unit: Unit,
        mut values: Vec<(ObjectId, f64)>,
    ) -> Self {
        assert!(
            values.iter().all(|(_, value)| value.is_finite()),
            "an external column value is finite"
        );
        values.sort_by_key(|(id, _)| id.raw());
        values.dedup_by_key(|(id, _)| id.raw());
        Self {
            label: label.into(),
            key: key.into(),
            unit,
            values,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn unit(&self) -> Unit {
        self.unit
    }

    pub fn values(&self) -> &[(ObjectId, f64)] {
        &self.values
    }

    pub fn value(&self, id: ObjectId) -> Option<f64> {
        self.values
            .binary_search_by_key(&id.raw(), |(held, _)| held.raw())
            .ok()
            .map(|slot| self.values[slot].1)
    }
}
