use serde::Serialize;
use serde_json::{Map, Value};

use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Text,
    Json,
}

#[derive(Debug)]
pub(crate) struct Reply {
    text: String,
    json: Map<String, Value>,
}

impl Reply {
    pub(crate) fn new(text: impl Into<String>, json: impl Serialize) -> Result<Self, Error> {
        let encoded = serde_json::to_string(&json)?;
        let Value::Object(json) = serde_json::from_str::<Value>(&encoded)? else {
            panic!("a command reply serializes to a json object");
        };
        Ok(Self {
            text: text.into(),
            json,
        })
    }
}

pub(crate) fn emit(reply: &Reply, format: Format) {
    match format {
        Format::Text => print!("{}", reply.text),
        Format::Json => {
            let mut object = reply.json.clone();
            object.insert("ok".to_string(), Value::Bool(true));
            println!("{}", Value::Object(object));
        }
    }
}

pub(crate) fn emit_error(error: &Error, format: Format) {
    match format {
        Format::Text => {
            if let Some(reply) = error.report() {
                print!("{}", reply.text);
            }
            eprintln!("error {error}");
        }
        Format::Json => {
            let mut object = error
                .report()
                .map_or_else(Map::new, |reply| reply.json.clone());
            object.insert("ok".to_string(), Value::Bool(false));
            object.insert(
                "error".to_string(),
                serde_json::json!({
                    "code": error.code(),
                    "message": error.to_string(),
                }),
            );
            println!("{}", Value::Object(object));
        }
    }
}
