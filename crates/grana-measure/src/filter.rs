use crate::measured::Measured;

#[derive(Clone, Debug, PartialEq)]
pub enum FilterRule {
    Range { minimum: f64, maximum: f64 },
    Categories(Vec<u32>),
}

impl FilterRule {
    pub fn range(minimum: f64, maximum: f64) -> Self {
        assert!(
            minimum.is_finite() && maximum.is_finite(),
            "a filter range is finite"
        );
        assert!(minimum <= maximum, "a filter range is ordered");
        Self::Range { minimum, maximum }
    }

    pub fn categories(selected: impl IntoIterator<Item = u32>) -> Self {
        let mut codes = selected.into_iter().collect::<Vec<_>>();
        codes.sort_unstable();
        codes.dedup();
        Self::Categories(codes)
    }

    pub fn admits(&self, value: f64) -> bool {
        match self {
            Self::Range { minimum, maximum } => *minimum <= value && value <= *maximum,
            Self::Categories(codes) => {
                value.is_finite()
                    && value >= 0.0
                    && value <= f64::from(u32::MAX)
                    && value.fract() == 0.0
                    && codes.binary_search(&(value as u32)).is_ok()
            }
        }
    }

    pub fn range_of(&self) -> Option<(f64, f64)> {
        match self {
            Self::Range { minimum, maximum } => Some((*minimum, *maximum)),
            Self::Categories(_) => None,
        }
    }

    pub fn codes(&self) -> Option<&[u32]> {
        match self {
            Self::Range { .. } => None,
            Self::Categories(codes) => Some(codes),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    column: usize,
    rule: FilterRule,
}

impl Filter {
    pub fn new(column: usize, minimum: f64, maximum: f64) -> Self {
        Self {
            column,
            rule: FilterRule::range(minimum, maximum),
        }
    }

    pub fn categories(column: usize, selected: impl IntoIterator<Item = u32>) -> Self {
        Self {
            column,
            rule: FilterRule::categories(selected),
        }
    }

    pub fn of(column: usize, rule: FilterRule) -> Self {
        Self { column, rule }
    }

    pub fn with_column(&self, column: usize) -> Self {
        Self {
            column,
            rule: self.rule.clone(),
        }
    }

    pub fn column(&self) -> usize {
        self.column
    }

    pub fn rule(&self) -> &FilterRule {
        &self.rule
    }

    pub fn range(&self) -> Option<(f64, f64)> {
        self.rule.range_of()
    }

    pub fn codes(&self) -> Option<&[u32]> {
        self.rule.codes()
    }

    pub fn admits(&self, value: Measured) -> bool {
        value.is_present_and(|value| self.rule.admits(value))
    }
}
