use crate::classifier::PROBABILITY_KEY;
use crate::column::{Column, Unit};
use crate::formula::Formula;
use crate::measured::Measured;
use crate::metric::Measurement;
use crate::sample::Sample;
use crate::table::Table;

pub(crate) const CLASS_KEY: &str = "class";
pub(crate) const CLASS_LABEL: &str = "class";
pub const CLASS_MINIMUM: u32 = 2;
pub const CLASS_MAXIMUM: u32 = 64;

pub(crate) fn class_column() -> Column {
    Column::new(CLASS_LABEL, CLASS_KEY, Unit::Count, 0).possibly_absent()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Grouping {
    Threshold(Threshold),
    Quantile(Quantile),
    Category { column: String },
    Rules(Rules),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    name: String,
    condition: Formula,
}

impl Rule {
    pub fn new(name: impl Into<String>, condition: Formula) -> Option<Self> {
        let name = name.into();
        (!name.trim().is_empty()).then_some(Self { name, condition })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn condition(&self) -> &Formula {
        &self.condition
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    classes: Vec<Rule>,
    fallback: Option<String>,
}

impl Rules {
    pub fn new(classes: Vec<Rule>, fallback: Option<String>) -> Option<Self> {
        if classes.is_empty() && fallback.is_none() {
            return None;
        }
        let mut names = classes
            .iter()
            .map(|rule| rule.name().to_string())
            .collect::<Vec<_>>();
        if let Some(fallback) = &fallback {
            names.push(fallback.clone());
        }
        if names.iter().any(|name| name.trim().is_empty())
            || names
                .iter()
                .enumerate()
                .any(|(index, name)| names[..index].contains(name))
            || names.len() > CLASS_MAXIMUM as usize
        {
            return None;
        }
        Some(Self { classes, fallback })
    }

    pub fn classes(&self) -> &[Rule] {
        &self.classes
    }

    pub fn fallback(&self) -> Option<&str> {
        self.fallback.as_deref()
    }

    fn categories(&self) -> Vec<String> {
        self.classes
            .iter()
            .map(|rule| rule.name().to_string())
            .chain(self.fallback.clone())
            .collect()
    }
}

impl Default for Grouping {
    fn default() -> Self {
        Self::Threshold(Threshold::DEFAULT)
    }
}

impl Grouping {
    pub fn column(&self) -> Column {
        class_column()
    }

    pub fn apply(&self, table: &Table, keys: &[String]) -> Option<(Column, Vec<Measured>)> {
        match self {
            Self::Threshold(_) | Self::Quantile(_) => {
                let values = self.codes(table, keys)?;
                Some((class_column(), values))
            }
            Self::Category { column } => {
                let source = table.column(column)?;
                let categories = table.columns()[source].categories()?.to_vec();
                let values = table.materialize(source);
                Some((
                    Column::categorical(CLASS_LABEL, CLASS_KEY, categories),
                    values.as_ref().clone(),
                ))
            }
            Self::Rules(rules) => {
                let categories = rules.categories();
                let mut sources = Vec::with_capacity(rules.classes.len());
                for rule in &rules.classes {
                    let mut columns = Vec::with_capacity(rule.condition().keys().len());
                    for key in rule.condition().keys() {
                        let column = table.column(key)?;
                        columns.push(table.materialize(column));
                    }
                    sources.push(columns);
                }
                let fallback = rules.fallback.as_ref().map(|_| rules.classes.len());
                let mut values = Vec::with_capacity(table.rows());
                for row in 0..table.rows() {
                    let mut code = None;
                    for (slot, rule) in rules.classes.iter().enumerate() {
                        let inputs = sources[slot]
                            .iter()
                            .map(|column| column.get(row).and_then(|value| value.present()))
                            .collect::<Vec<_>>();
                        if inputs.iter().all(Option::is_some)
                            && rule
                                .condition()
                                .evaluate(&inputs)
                                .is_some_and(|value| value != 0.0)
                        {
                            code = Some(slot);
                            break;
                        }
                    }
                    let code = code.or(fallback);
                    values
                        .push(code.map_or(Measured::ABSENT, |code| Measured::new(code as f64, 1)));
                }
                Some((
                    Column::categorical(CLASS_LABEL, CLASS_KEY, categories),
                    values,
                ))
            }
        }
    }

    fn codes(&self, table: &Table, keys: &[String]) -> Option<Vec<Measured>> {
        let values = match self {
            Self::Threshold(_) => {
                let values = table.materialize(table.column(PROBABILITY_KEY)?);
                let Self::Threshold(threshold) = self else {
                    unreachable!("the threshold grouping reads the classifier score");
                };
                values
                    .iter()
                    .map(|value| {
                        value
                            .present()
                            .map_or(Measured::ABSENT, |score| threshold.measured(score))
                    })
                    .collect::<Vec<_>>()
            }
            Self::Quantile(quantile) => {
                let values = table.materialize(table.column(&quantile.measurement.key(keys))?);
                quantile.codes(&values)?
            }
            Self::Category { .. } | Self::Rules(_) => return None,
        };
        Some(values)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Threshold(f64);

impl Threshold {
    pub const DEFAULT: Self = Self(0.5);

    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && 0.0 < value && value < 1.0).then_some(Self(value))
    }

    pub fn value(self) -> f64 {
        self.0
    }

    fn measured(self, score: f64) -> Measured {
        Measured::new(if score >= self.0 { 1.0 } else { 0.0 }, 1)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quantile {
    measurement: Measurement,
    classes: u32,
}

impl Quantile {
    pub fn new(measurement: Measurement, classes: u32) -> Option<Self> {
        (CLASS_MINIMUM..=CLASS_MAXIMUM)
            .contains(&classes)
            .then_some(Self {
                measurement,
                classes,
            })
    }

    pub fn measurement(&self) -> Measurement {
        self.measurement
    }

    pub fn classes(&self) -> u32 {
        self.classes
    }

    fn codes(&self, values: &[Measured]) -> Option<Vec<Measured>> {
        let sample = Sample::new(values.iter().filter_map(|value| value.present()).collect())?;
        let classes = f64::from(self.classes);
        let edges = (1..self.classes)
            .map(|order| sample.quantile(100.0 * f64::from(order) / classes))
            .collect::<Vec<_>>();
        Some(
            values
                .iter()
                .map(|value| {
                    value.present().map_or(Measured::ABSENT, |value| {
                        let code = edges.partition_point(|edge| *edge < value);
                        Measured::new(code as f64, 1)
                    })
                })
                .collect(),
        )
    }
}
