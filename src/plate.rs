use crate::Error;

#[derive(Clone, Debug, Default)]
pub(crate) struct PlateFilter {
    wells: Vec<String>,
    field: Option<usize>,
}

impl PlateFilter {
    pub(crate) fn new(wells: &[String], field: Option<usize>) -> Result<Self, Error> {
        let mut selected = Vec::new();
        for value in wells {
            for part in value.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                if !selected
                    .iter()
                    .any(|held: &String| held.eq_ignore_ascii_case(part))
                {
                    selected.push(part.to_string());
                }
            }
        }
        if !wells.is_empty() && selected.is_empty() {
            return Err(Error::invalid_hint(
                "--well needs a well name such as C07",
                "pass --well C07 or omit --well",
            ));
        }
        Ok(Self {
            wells: selected,
            field,
        })
    }

    pub(crate) fn active(&self) -> bool {
        !self.wells.is_empty() || self.field.is_some()
    }

    pub(crate) fn wells(&self) -> &[String] {
        &self.wells
    }

    pub(crate) fn field(&self) -> Option<usize> {
        self.field
    }

    pub(crate) fn describe(&self) -> String {
        let mut text = self.wells.join(",");
        if let Some(field) = self.field {
            text.push_str(&format!("@field={field}"));
        }
        text
    }

    pub(crate) fn matches(&self, label: &str, row: usize, column: usize, field: usize) -> bool {
        if let Some(field_index) = self.field
            && field != field_index
        {
            return false;
        }
        if self.wells.is_empty() {
            return true;
        }
        self.wells.iter().any(|query| {
            query.eq_ignore_ascii_case(label)
                || grana_format::core::plate::parse_well(query)
                    .is_some_and(|(r, c)| r as usize == row && c as usize == column)
        })
    }
}
