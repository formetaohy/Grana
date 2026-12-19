use std::fmt;
use std::sync::Arc;

use grana_display::{Coloring, Extent};
use grana_measure::{Aggregate, ColocMetric, Column, OBJECT_KEY, RelationField, Statistic};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ColumnKey(Arc<str>);

impl ColumnKey {
    fn of(key: impl Into<Arc<str>>) -> Self {
        let key = key.into();
        assert!(!key.trim().is_empty(), "a column key names a column");
        assert_eq!(
            key.as_ref(),
            key.trim(),
            "a column key names a column without padding"
        );
        Self(key)
    }

    pub fn new(key: impl Into<Arc<str>>) -> Self {
        Self::of(key)
    }

    pub fn object() -> Self {
        Self::of(OBJECT_KEY)
    }

    pub fn restore(key: String) -> Option<Self> {
        if key.trim().is_empty() || key != key.trim() {
            return None;
        }
        Some(Self(Arc::from(key)))
    }

    pub fn key(&self) -> &str {
        &self.0
    }

    pub fn is_object(&self) -> bool {
        self.key() == OBJECT_KEY
    }

    fn starts_with_part(&self, prefix: &str) -> bool {
        self.key()
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('_'))
    }

    pub fn replace_relation(&mut self, from: &str, to: &str) -> bool {
        let Some(rest) = self
            .key()
            .strip_prefix(from)
            .and_then(|rest| rest.strip_prefix('_'))
        else {
            return false;
        };
        if !relation_suffix(rest) {
            return false;
        }
        self.0 = Arc::from(format!("{to}_{rest}"));
        true
    }

    pub fn relation_matches(&self, relation_key: &str) -> bool {
        self.key()
            .strip_prefix(relation_key)
            .and_then(|rest| rest.strip_prefix('_'))
            .is_some_and(relation_suffix)
    }

    pub fn child_matches(&self, child_key: &str) -> bool {
        child_key != OBJECT_KEY
            && self
                .key()
                .strip_prefix(child_key)
                .and_then(|rest| rest.strip_prefix('_'))
                .is_some_and(child_suffix)
    }

    pub fn coloc_matches(&self) -> bool {
        ColocMetric::ALL
            .into_iter()
            .any(|metric| self.starts_with_part(metric.name()))
    }
}

fn relation_suffix(rest: &str) -> bool {
    RelationField::ALL.iter().any(|field| {
        let field_key = field.key();
        rest == field_key
            || Aggregate::ALL
                .iter()
                .any(|aggregate| rest == format!("{field_key}_{}", aggregate.key()))
    })
}

fn child_suffix(rest: &str) -> bool {
    rest == "count"
        || Statistic::ALL.iter().any(|statistic| {
            rest.strip_suffix(statistic.key())
                .and_then(|prefix| prefix.strip_suffix('_'))
                .is_some_and(|metric| !metric.is_empty())
        })
}

impl fmt::Display for ColumnKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(crate) fn effective_extent(
    manual: Option<Extent>,
    metadata: &Column,
    extent: Option<(f64, f64)>,
) -> Option<Extent> {
    if let Some(manual) = manual {
        return Some(manual);
    }
    if metadata.is_categorical() {
        return None;
    }
    extent.map(|(low, high)| (low as f32, high as f32))
}

pub(crate) fn classify(
    coloring: &Coloring<ColumnKey>,
    metadata: &Column,
    extent: Option<Extent>,
    values: impl IntoIterator<Item = f64>,
    fallback: [f32; 3],
) -> Vec<[f32; 3]> {
    if let Some(categories) = metadata.categories() {
        return values
            .into_iter()
            .map(|value| {
                if value.is_finite() && value >= 0.0 {
                    let code = value.round() as usize;
                    if code < categories.len() {
                        return grana_display::categorical(code);
                    }
                }
                fallback
            })
            .collect();
    }
    let Some(extent) = extent else {
        return values.into_iter().map(|_| fallback).collect();
    };
    values
        .into_iter()
        .map(|value| {
            if value.is_finite() {
                coloring.color(extent, value as f32)
            } else {
                fallback
            }
        })
        .collect()
}
