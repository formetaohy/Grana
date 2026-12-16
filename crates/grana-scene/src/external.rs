use grana_measure::Unit;
use grana_object::ObjectId;

#[derive(Clone, Debug, PartialEq)]
pub struct ExternalColumn {
    label: String,
    key: String,
    kind: ExternalKind,
}

#[derive(Clone, Debug, PartialEq)]
enum ExternalKind {
    Number {
        unit: Unit,
        values: Vec<(ObjectId, f64)>,
    },
    Category {
        categories: Vec<String>,
        codes: Vec<(ObjectId, u32)>,
    },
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
            kind: ExternalKind::Number { unit, values },
        }
    }

    pub fn categorical(
        label: impl Into<String>,
        key: impl Into<String>,
        categories: Vec<String>,
        mut codes: Vec<(ObjectId, u32)>,
    ) -> Self {
        assert!(
            !categories.is_empty(),
            "a categorical external column names at least one category"
        );
        assert!(
            codes
                .iter()
                .all(|(_, code)| (*code as usize) < categories.len()),
            "a categorical external code names a listed category"
        );
        codes.sort_by_key(|(id, _)| id.raw());
        codes.dedup_by_key(|(id, _)| id.raw());
        Self {
            label: label.into(),
            key: key.into(),
            kind: ExternalKind::Category { categories, codes },
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn unit(&self) -> Unit {
        match &self.kind {
            ExternalKind::Number { unit, .. } => *unit,
            ExternalKind::Category { .. } => Unit::Count,
        }
    }

    pub fn is_categorical(&self) -> bool {
        matches!(self.kind, ExternalKind::Category { .. })
    }

    pub fn categories(&self) -> Option<&[String]> {
        match &self.kind {
            ExternalKind::Number { .. } => None,
            ExternalKind::Category { categories, .. } => Some(categories),
        }
    }

    pub fn numbers(&self) -> Option<&[(ObjectId, f64)]> {
        match &self.kind {
            ExternalKind::Number { values, .. } => Some(values),
            ExternalKind::Category { .. } => None,
        }
    }

    pub fn code_values(&self) -> Option<&[(ObjectId, u32)]> {
        match &self.kind {
            ExternalKind::Number { .. } => None,
            ExternalKind::Category { codes, .. } => Some(codes),
        }
    }

    pub fn values(&self) -> Option<&[(ObjectId, f64)]> {
        self.numbers()
    }

    pub fn value(&self, id: ObjectId) -> Option<f64> {
        let ExternalKind::Number { values, .. } = &self.kind else {
            return None;
        };
        values
            .binary_search_by_key(&id.raw(), |(held, _)| held.raw())
            .ok()
            .map(|slot| values[slot].1)
    }

    pub fn code(&self, id: ObjectId) -> Option<u32> {
        let ExternalKind::Category { codes, .. } = &self.kind else {
            return None;
        };
        codes
            .binary_search_by_key(&id.raw(), |(held, _)| held.raw())
            .ok()
            .map(|slot| codes[slot].1)
    }

    pub fn category(&self, id: ObjectId) -> Option<&str> {
        let ExternalKind::Category { categories, codes } = &self.kind else {
            return None;
        };
        let slot = codes
            .binary_search_by_key(&id.raw(), |(held, _)| held.raw())
            .ok()?;
        categories.get(codes[slot].1 as usize).map(String::as_str)
    }

    pub fn merged(&self, other: &Self) -> Self {
        assert_eq!(
            self.label, other.label,
            "merged external columns carry the same label"
        );
        assert_eq!(
            self.key, other.key,
            "merged external columns carry the same key"
        );
        match (&self.kind, &other.kind) {
            (
                ExternalKind::Number { unit, values },
                ExternalKind::Number {
                    unit: other_unit,
                    values: other_values,
                },
            ) => {
                assert_eq!(
                    unit, other_unit,
                    "merged numeric external columns share a unit"
                );
                let mut combined = values.clone();
                combined.extend_from_slice(other_values);
                Self::new(self.label.clone(), self.key.clone(), *unit, combined)
            }
            (
                ExternalKind::Category { categories, codes },
                ExternalKind::Category {
                    categories: other_categories,
                    codes: other_codes,
                },
            ) => {
                let mut merged = categories.clone();
                let mut remap = Vec::with_capacity(other_categories.len());
                for category in other_categories {
                    let slot = match merged.iter().position(|held| held == category) {
                        Some(slot) => slot,
                        None => {
                            merged.push(category.clone());
                            merged.len() - 1
                        }
                    };
                    remap.push(slot as u32);
                }
                let mut combined = codes.clone();
                combined.extend(
                    other_codes
                        .iter()
                        .map(|(id, code)| (*id, remap[*code as usize])),
                );
                Self::categorical(self.label.clone(), self.key.clone(), merged, combined)
            }
            _ => panic!("merged external columns carry the same kind"),
        }
    }
}
