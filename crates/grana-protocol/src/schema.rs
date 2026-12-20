use serde_json::Value;

use crate::{Protocol, ProtocolError};

impl Protocol {
    pub fn schema() -> Value {
        serde_json::to_value(schemars::schema_for!(Protocol))
            .expect("the protocol schema serializes")
    }

    pub fn schema_named(name: &str) -> Result<Value, ProtocolError> {
        let schema = Self::schema();
        if name == "Protocol" {
            return Ok(schema);
        }
        let definitions = schema
            .get("$defs")
            .and_then(Value::as_object)
            .ok_or_else(|| {
                ProtocolError::Invalid("the protocol schema holds no definitions".to_string())
            })?;
        definitions.get(name).cloned().ok_or_else(|| {
            ProtocolError::Invalid(format!("the protocol schema holds no type named {name}"))
        })
    }

    pub fn schema_names() -> Vec<String> {
        let schema = Self::schema();
        let mut names = schema
            .get("$defs")
            .and_then(Value::as_object)
            .map(|definitions| definitions.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        names.sort();
        names
    }

    pub fn schema_text(name: Option<&str>) -> Result<String, ProtocolError> {
        let value = match name {
            Some(name) => Self::schema_named(name)?,
            None => Self::schema(),
        };
        serde_json::to_string_pretty(&value).map_err(|error| {
            ProtocolError::Invalid(format!("the schema does not serialize: {error}"))
        })
    }
}
