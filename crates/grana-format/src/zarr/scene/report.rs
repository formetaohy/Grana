use serde_json::Value;

use crate::zarr::metadata::{Axis, AxisKind, AxisUnit, System};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneAxis {
    name: String,
    kind: String,
    unit: Option<&'static str>,
    orientation: Option<&'static str>,
}

impl SceneAxis {
    fn of(axis: &Axis) -> Self {
        let kind = match axis.kind() {
            AxisKind::Space => "space".to_string(),
            AxisKind::Time => "time".to_string(),
            AxisKind::Channel => "channel".to_string(),
            AxisKind::Other => axis.declared_type().unwrap_or("other").to_string(),
        };
        let unit = match axis.unit() {
            Some(AxisUnit::Space(_)) => Some("micrometer"),
            Some(AxisUnit::Time(_)) => Some("second"),
            None => None,
        };
        Self {
            name: axis.name().to_string(),
            kind,
            unit,
            orientation: axis.orientation().map(grana_volume::Orientation::name),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn unit(&self) -> Option<&str> {
        self.unit
    }

    pub fn orientation(&self) -> Option<&str> {
        self.orientation
    }

    pub fn label(&self) -> String {
        let mut parts = vec![self.name.clone(), self.kind.clone()];
        if let Some(unit) = self.unit {
            parts.push(unit.to_string());
        }
        if let Some(orientation) = self.orientation {
            parts.push(orientation.to_string());
        }
        parts.join(":")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneSystem {
    name: String,
    axes: Vec<SceneAxis>,
}

impl SceneSystem {
    fn of(system: &System) -> Self {
        Self {
            name: system.name().to_string(),
            axes: system.axes().iter().map(SceneAxis::of).collect(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn axes(&self) -> &[SceneAxis] {
        &self.axes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneTransform {
    input_path: String,
    input_name: String,
    output_path: String,
    output_name: String,
    steps: Vec<String>,
}

impl SceneTransform {
    pub(crate) fn new(
        input_path: String,
        input_name: String,
        output_path: String,
        output_name: String,
        steps: Vec<String>,
    ) -> Self {
        Self {
            input_path: input_path.trim_start_matches('/').to_string(),
            input_name,
            output_path: output_path.trim_start_matches('/').to_string(),
            output_name,
            steps,
        }
    }

    pub fn input_path(&self) -> &str {
        &self.input_path
    }

    pub fn input_name(&self) -> &str {
        &self.input_name
    }

    pub fn output_path(&self) -> &str {
        &self.output_path
    }

    pub fn output_name(&self) -> &str {
        &self.output_name
    }

    pub fn steps(&self) -> &[String] {
        &self.steps
    }

    fn input_label(&self) -> String {
        endpoint_label(&self.input_path, &self.input_name)
    }

    fn output_label(&self) -> String {
        endpoint_label(&self.output_path, &self.output_name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneMember {
    path: String,
    system: String,
    connected: bool,
}

impl SceneMember {
    pub(crate) fn new(path: String, system: String, connected: bool) -> Self {
        Self {
            path: path.trim_start_matches('/').to_string(),
            system,
            connected,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    pub fn connected(&self) -> bool {
        self.connected
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneInfo {
    systems: Vec<SceneSystem>,
    transforms: Vec<SceneTransform>,
    members: Vec<SceneMember>,
}

impl SceneInfo {
    pub(crate) fn new(
        systems: Vec<System>,
        transforms: Vec<SceneTransform>,
        members: Vec<SceneMember>,
    ) -> Self {
        Self {
            systems: systems.iter().map(SceneSystem::of).collect(),
            transforms,
            members,
        }
    }

    pub fn systems(&self) -> &[SceneSystem] {
        &self.systems
    }

    pub fn transforms(&self) -> &[SceneTransform] {
        &self.transforms
    }

    pub fn members(&self) -> &[SceneMember] {
        &self.members
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines =
            Vec::with_capacity(1 + self.systems.len() + self.transforms.len() + self.members.len());
        lines.push(format!(
            "scene systems={} transforms={} members={}",
            self.systems.len(),
            self.transforms.len(),
            self.members.len()
        ));
        for system in &self.systems {
            let axes = system
                .axes
                .iter()
                .map(SceneAxis::label)
                .collect::<Vec<_>>()
                .join(",");
            lines.push(format!("system {} {axes}", system.name));
        }
        for transform in &self.transforms {
            lines.push(format!(
                "transform {} {} {}",
                transform.input_label(),
                transform.output_label(),
                transform.steps.join(">")
            ));
        }
        for member in &self.members {
            let state = match member.connected {
                true => "ok",
                false => "disconnected",
            };
            lines.push(format!("member {} {} {state}", member.path, member.system));
        }
        lines
    }
}

fn endpoint_label(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_string()
    } else {
        format!("{path}:{name}")
    }
}

pub(crate) fn steps(value: &Value) -> Vec<String> {
    let mut found = Vec::new();
    collect(value, &mut found);
    found
}

fn collect(value: &Value, found: &mut Vec<String>) {
    match value.get("type").and_then(Value::as_str) {
        Some("sequence") => {
            if let Some(entries) = value.get("transformations").and_then(Value::as_array) {
                for entry in entries {
                    collect(entry, found);
                }
            } else {
                found.push("sequence".to_string());
            }
        }
        Some(kind) => found.push(kind.to_string()),
        None => found.push("unknown".to_string()),
    }
}
