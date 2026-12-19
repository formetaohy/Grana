use toml::Value;

use crate::Protocol;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolChange {
    path: String,
    before: Option<String>,
    after: Option<String>,
}

impl ProtocolChange {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn before(&self) -> Option<&str> {
        self.before.as_deref()
    }

    pub fn after(&self) -> Option<&str> {
        self.after.as_deref()
    }

    pub fn line(&self) -> String {
        match (&self.before, &self.after) {
            (None, Some(after)) => format!("+ {} = {after}", self.path),
            (Some(before), None) => format!("- {} = {before}", self.path),
            (Some(before), Some(after)) => format!("~ {}: {before} -> {after}", self.path),
            (None, None) => String::new(),
        }
    }
}

impl Protocol {
    pub fn changes(&self, other: &Protocol) -> Vec<ProtocolChange> {
        let left = Value::try_from(self).expect("a checked protocol serializes to toml");
        let right = Value::try_from(other).expect("a checked protocol serializes to toml");
        let mut changes = Vec::new();
        diff_value("", &left, &right, &mut changes);
        changes
    }
}

fn diff_value(path: &str, left: &Value, right: &Value, changes: &mut Vec<ProtocolChange>) {
    if left == right {
        return;
    }
    match (left, right) {
        (Value::Table(left), Value::Table(right)) => {
            let mut keys = left.keys().chain(right.keys()).cloned().collect::<Vec<_>>();
            keys.sort();
            keys.dedup();
            for key in keys {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                match (left.get(&key), right.get(&key)) {
                    (Some(left), Some(right)) => diff_value(&child, left, right, changes),
                    (Some(left), None) => changes.push(ProtocolChange {
                        path: child,
                        before: Some(text(left)),
                        after: None,
                    }),
                    (None, Some(right)) => changes.push(ProtocolChange {
                        path: child,
                        before: None,
                        after: Some(text(right)),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(left), Value::Array(right)) => {
            let count = left.len().max(right.len());
            for index in 0..count {
                let child = format!("{path}[{index}]");
                match (left.get(index), right.get(index)) {
                    (Some(left), Some(right)) => diff_value(&child, left, right, changes),
                    (Some(left), None) => changes.push(ProtocolChange {
                        path: child,
                        before: Some(text(left)),
                        after: None,
                    }),
                    (None, Some(right)) => changes.push(ProtocolChange {
                        path: child,
                        before: None,
                        after: Some(text(right)),
                    }),
                    (None, None) => {}
                }
            }
        }
        (left, right) => changes.push(ProtocolChange {
            path: path.to_string(),
            before: Some(text(left)),
            after: Some(text(right)),
        }),
    }
}

fn text(value: &Value) -> String {
    let text = match value {
        Value::String(text) => format!("{text:?}"),
        value => value.to_string(),
    };
    let limit = 160;
    if text.chars().count() > limit {
        let mut shortened = text.chars().take(limit).collect::<String>();
        shortened.push_str("...");
        shortened
    } else {
        text
    }
}
