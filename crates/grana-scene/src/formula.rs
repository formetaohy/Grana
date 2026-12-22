use grana_measure::Formula;

#[derive(Clone, Debug, PartialEq)]
pub struct FormulaColumn {
    label: String,
    key: String,
    formula: Formula,
}

pub fn valid_key(key: &str) -> bool {
    let mut characters = key.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

impl FormulaColumn {
    pub fn new(
        label: impl Into<String>,
        key: impl Into<String>,
        expression: &str,
    ) -> Result<Self, grana_base::fault::Fault> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(grana_base::fault::Fault::FormulaExpression {
                detail: "a formula column carries a name".to_string(),
            });
        }
        let key = key.into();
        if !valid_key(&key) {
            return Err(grana_base::fault::Fault::FormulaKey { key });
        }
        let formula = Formula::parse(expression).map_err(|error| {
            grana_base::fault::Fault::FormulaExpression {
                detail: error.to_string(),
            }
        })?;
        Ok(Self {
            label,
            key,
            formula,
        })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn expression(&self) -> &str {
        self.formula.expression()
    }

    pub fn formula(&self) -> &Formula {
        &self.formula
    }
}
