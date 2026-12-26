use crate::spec::{DerivedSpec, SourceSpec};
use crate::{Protocol, ProtocolError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowKind {
    Register,
    Drift,
    Channel,
    Set,
    Relation,
    Coloc,
    Label,
    Composition,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowParameter {
    pub name: String,
    pub value: f64,
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkflowStep {
    pub id: String,
    pub kind: WorkflowKind,
    pub name: String,
    pub detail: String,
    pub enabled: bool,
    pub parameters: Vec<WorkflowParameter>,
}

impl WorkflowStep {
    fn new(
        id: String,
        kind: WorkflowKind,
        name: String,
        detail: String,
        enabled: bool,
        parameters: Vec<WorkflowParameter>,
    ) -> Self {
        Self {
            id,
            kind,
            name,
            detail,
            enabled,
            parameters,
        }
    }
}

impl Protocol {
    pub fn workflow(&self) -> Vec<WorkflowStep> {
        let mut steps = Vec::new();
        let enabled = |id: &str| !self.disabled.iter().any(|held| held == id);
        if let Some(registration) = &self.registration {
            let id = "register".to_string();
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Register,
                registration.reference.clone(),
                format!("{} channels", registration.warps.len()),
                enabled(&id),
                Vec::new(),
            ));
        }
        for drift in &self.drifts {
            let id = format!("drift:{}", drift.channel);
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Drift,
                drift.channel.clone(),
                format!(
                    "{} frames aligned to frame {}",
                    drift.warps.len(),
                    drift.reference + 1
                ),
                enabled(&id),
                Vec::new(),
            ));
        }
        for spec in &self.derived {
            let id = format!("derived:{}", spec.name());
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Channel,
                spec.name().to_string(),
                derived_detail(spec),
                enabled(&id),
                derived_parameters(spec),
            ));
        }
        for set in &self.sets {
            let id = format!("set:{}", set.key);
            let parameters = set
                .source
                .sweep_parameters()
                .into_iter()
                .map(|(name, value)| WorkflowParameter {
                    name: name.to_string(),
                    value,
                    whole: whole_parameter(name),
                })
                .collect();
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Set,
                set.name.clone(),
                source_detail(&set.source),
                enabled(&id),
                parameters,
            ));
        }
        for relation in &self.relations {
            let id = format!(
                "relation:{}:{}:{}",
                relation.source, relation.target, relation.shift
            );
            let source = self.name_of(&relation.source).unwrap_or(&relation.source);
            let target = self.name_of(&relation.target).unwrap_or(&relation.target);
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Relation,
                format!("{source} → {target}"),
                format!("offset {}", relation.shift),
                enabled(&id),
                Vec::new(),
            ));
        }
        if let Some(coloc) = &self.coloc {
            let id = "coloc".to_string();
            let pairs = coloc
                .pairs
                .iter()
                .map(|pair| format!("{} · {}", pair.a, pair.b))
                .collect::<Vec<_>>()
                .join(", ");
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Coloc,
                "Colocalization".to_string(),
                pairs,
                enabled(&id),
                Vec::new(),
            ));
        }
        for key in &self.label_images {
            let id = format!("label:{key}");
            let name = self.name_of(key).unwrap_or(key).to_string();
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Label,
                name,
                "label image".to_string(),
                enabled(&id),
                Vec::new(),
            ));
        }
        if let Some(composition) = &self.composition {
            let id = "composition".to_string();
            let names = composition
                .sets
                .iter()
                .map(|key| self.name_of(key).unwrap_or(key))
                .collect::<Vec<_>>()
                .join(" + ");
            steps.push(WorkflowStep::new(
                id.clone(),
                WorkflowKind::Composition,
                "Composition".to_string(),
                names,
                enabled(&id),
                Vec::new(),
            ));
        }
        steps
    }

    pub fn with_step_enabled(mut self, step: &str, enabled: bool) -> Result<Self, ProtocolError> {
        if !self.step_exists(step) {
            return Err(ProtocolError::Invalid(format!(
                "the protocol holds no workflow step {step}"
            )));
        }
        if enabled {
            self.disabled.retain(|held| held != step);
        } else if !self.disabled.iter().any(|held| held == step) {
            self.disabled.push(step.to_string());
        }
        self.checked()
    }

    pub fn with_parameter(
        mut self,
        step: &str,
        parameter: &str,
        value: f64,
    ) -> Result<Self, ProtocolError> {
        if let Some(name) = step.strip_prefix("derived:") {
            let spec = self
                .derived
                .iter_mut()
                .find(|spec| spec.name() == name)
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!("the protocol holds no derived channel {name}"))
                })?;
            if !set_derived_parameter(spec, parameter, value)? {
                return Err(ProtocolError::Invalid(format!(
                    "the workflow step {step} has no parameter {parameter}"
                )));
            }
        } else if let Some(key) = step.strip_prefix("set:") {
            let set = self
                .sets
                .iter_mut()
                .find(|set| set.key == key)
                .ok_or_else(|| {
                    ProtocolError::Invalid(format!("the protocol holds no object set {key}"))
                })?;
            set.source.set_sweep_parameter(parameter, value)?;
        } else {
            return Err(ProtocolError::Invalid(format!(
                "the workflow step {step} has no parameter {parameter}"
            )));
        }
        self.checked()
    }

    pub fn effective(&self) -> Result<Protocol, ProtocolError> {
        let mut effective = self.clone();
        effective.remove_disabled()?;
        effective.checked()
    }

    fn step_exists(&self, step: &str) -> bool {
        step == "register" && self.registration.is_some()
            || step == "coloc" && self.coloc.is_some()
            || step == "composition" && self.composition.is_some()
            || step
                .strip_prefix("drift:")
                .is_some_and(|name| self.drifts.iter().any(|drift| drift.channel == name))
            || step
                .strip_prefix("derived:")
                .is_some_and(|name| self.derived.iter().any(|spec| spec.name() == name))
            || step
                .strip_prefix("set:")
                .is_some_and(|key| self.sets.iter().any(|set| set.key == key))
            || step
                .strip_prefix("label:")
                .is_some_and(|key| self.label_images.iter().any(|held| held == key))
            || step.strip_prefix("relation:").is_some_and(|rest| {
                self.relations.iter().any(|relation| {
                    format!("{}:{}:{}", relation.source, relation.target, relation.shift) == rest
                })
            })
    }

    pub(crate) fn validate_disabled(&self) -> Result<(), ProtocolError> {
        let mut seen: Vec<&str> = Vec::new();
        for step in &self.disabled {
            if !self.step_exists(step) {
                return Err(ProtocolError::Invalid(format!(
                    "the protocol switches off the unknown workflow step {step}"
                )));
            }
            if seen.contains(&step.as_str()) {
                return Err(ProtocolError::Invalid(format!(
                    "the protocol switches off the workflow step {step} twice"
                )));
            }
            seen.push(step.as_str());
        }
        Ok(())
    }

    fn remove_disabled(&mut self) -> Result<(), ProtocolError> {
        let disabled = std::mem::take(&mut self.disabled);
        if disabled.is_empty() {
            return Ok(());
        }
        self.disabled = disabled;
        self.validate_disabled()?;
        let disabled = std::mem::take(&mut self.disabled);
        let off = |id: &str| disabled.iter().any(|held| held == id);
        if off("register") {
            self.registration = None;
        }
        self.drifts
            .retain(|drift| !off(&format!("drift:{}", drift.channel)));
        let kept = self
            .derived
            .iter()
            .map(|spec| !off(&format!("derived:{}", spec.name())))
            .collect::<Vec<_>>();
        if kept.iter().any(|keep| !keep) {
            let base = self.channels.len().saturating_sub(self.derived.len());
            let mut channels = self.channels[..base].to_vec();
            let mut derived = Vec::new();
            for (index, spec) in self.derived.iter().enumerate() {
                if !kept[index] {
                    continue;
                }
                if let Some(channel) = self.channels.get(base + index) {
                    channels.push(channel.clone());
                }
                derived.push(spec.clone());
            }
            self.channels = channels;
            self.derived = derived;
        }
        self.sets.retain(|set| !off(&format!("set:{}", set.key)));
        let keys = self
            .sets
            .iter()
            .map(|set| set.key.as_str())
            .collect::<Vec<_>>();
        if let Some(origin) = &mut self.origin {
            origin
                .sets
                .retain(|expected| keys.contains(&expected.set.as_str()));
        }
        self.profiles
            .retain(|profile| keys.contains(&profile.set.as_str()));
        self.distance_profiles
            .retain(|profile| keys.contains(&profile.set.as_str()));
        if let Some(filter) = &self.mask_filter
            && (!keys.contains(&filter.source.as_str()) || !keys.contains(&filter.target.as_str()))
        {
            self.mask_filter = None;
        }
        self.relations.retain(|relation| {
            !off(&format!(
                "relation:{}:{}:{}",
                relation.source, relation.target, relation.shift
            ))
        });
        if off("coloc") {
            self.coloc = None;
        }
        self.label_images
            .retain(|key| !off(&format!("label:{key}")));
        if off("composition") {
            self.composition = None;
        }
        Ok(())
    }
}

fn whole_parameter(name: &str) -> bool {
    matches!(name, "dark" | "minimum" | "iterations" | "target")
}

fn derived_detail(spec: &DerivedSpec) -> String {
    let operator = match spec {
        DerivedSpec::Mask(_) => "mask",
        DerivedSpec::Restore(_) => "restore",
        DerivedSpec::Smooth(_) => "smooth",
        DerivedSpec::Threshold(_) => "threshold",
        DerivedSpec::Median(_) => "median",
        DerivedSpec::Morphology(_) => "morphology",
        DerivedSpec::Enhance(spec) => match spec.operator {
            crate::EnhanceKind::Gradient => "gradient",
            crate::EnhanceKind::Tubeness => "tubeness",
            crate::EnhanceKind::Dog => "difference of gaussians",
        },
        DerivedSpec::Background(_) => "background",
        DerivedSpec::Ratio(_) => "ratio",
        DerivedSpec::Bleach(_) => "bleach",
        DerivedSpec::Linear(_) => "linear",
        DerivedSpec::Stain(_) => "stain",
        DerivedSpec::Boolean(_) => "boolean",
        DerivedSpec::Plugin(_) => "plugin",
        DerivedSpec::PixelClassifier(_) => "pixel classifier",
        DerivedSpec::Distance(_) => "distance",
    };
    format!("{operator} · {}", spec.channel())
}

fn derived_parameters(spec: &DerivedSpec) -> Vec<WorkflowParameter> {
    fn parameter(name: &str, value: f64, whole: bool) -> WorkflowParameter {
        WorkflowParameter {
            name: name.to_string(),
            value,
            whole,
        }
    }
    match spec {
        DerivedSpec::Mask(_)
        | DerivedSpec::Ratio(_)
        | DerivedSpec::Bleach(_)
        | DerivedSpec::Stain(_)
        | DerivedSpec::Boolean(_) => Vec::new(),
        DerivedSpec::Restore(spec) => {
            let mut parameters = vec![parameter("iterations", f64::from(spec.iterations), true)];
            if spec.measured.is_none() {
                parameters.extend([
                    parameter(
                        "numerical_aperture",
                        f64::from(spec.numerical_aperture),
                        false,
                    ),
                    parameter("wavelength", f64::from(spec.wavelength), false),
                    parameter("immersion", f64::from(spec.immersion), false),
                    parameter("sample", f64::from(spec.sample), false),
                    parameter("depth", f64::from(spec.depth), false),
                ]);
            }
            parameters
        }
        DerivedSpec::Smooth(spec) => vec![parameter("sigma", f64::from(spec.sigma), false)],
        DerivedSpec::Threshold(spec) => {
            vec![parameter("threshold", f64::from(spec.threshold), false)]
        }
        DerivedSpec::Median(spec) => vec![parameter("radius", f64::from(spec.radius), false)],
        DerivedSpec::Morphology(spec) => vec![parameter("radius", f64::from(spec.radius), false)],
        DerivedSpec::Enhance(spec) => vec![parameter("sigma", f64::from(spec.sigma), false)],
        DerivedSpec::Background(spec) => vec![parameter("radius", f64::from(spec.radius), false)],
        DerivedSpec::Linear(spec) => vec![parameter("offset", f64::from(spec.offset), false)],
        DerivedSpec::Plugin(spec) => spec
            .params
            .iter()
            .enumerate()
            .map(|(index, value)| parameter(&format!("param[{index}]"), f64::from(*value), false))
            .collect(),
        DerivedSpec::PixelClassifier(spec) => spec
            .sigma
            .map(|sigma| vec![parameter("sigma", f64::from(sigma), false)])
            .unwrap_or_default(),
        DerivedSpec::Distance(spec) => {
            vec![parameter(
                "max_distance",
                f64::from(spec.max_distance),
                false,
            )]
        }
    }
}

fn set_derived_parameter(
    spec: &mut DerivedSpec,
    parameter: &str,
    value: f64,
) -> Result<bool, ProtocolError> {
    fn float(value: f64, parameter: &str) -> Result<f32, ProtocolError> {
        if value.is_finite() {
            Ok(value as f32)
        } else {
            Err(ProtocolError::Invalid(format!(
                "the workflow parameter {parameter} needs a finite value"
            )))
        }
    }
    fn count(value: f64, parameter: &str) -> Result<u32, ProtocolError> {
        if value.is_finite() && value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&value)
        {
            Ok(value as u32)
        } else {
            Err(ProtocolError::Invalid(format!(
                "the workflow parameter {parameter} needs a whole count"
            )))
        }
    }
    match spec {
        DerivedSpec::Mask(_)
        | DerivedSpec::Ratio(_)
        | DerivedSpec::Bleach(_)
        | DerivedSpec::Stain(_)
        | DerivedSpec::Boolean(_) => Ok(false),
        DerivedSpec::Restore(spec) => match parameter {
            "iterations" => {
                spec.iterations = count(value, parameter)?;
                Ok(true)
            }
            "numerical_aperture" if spec.measured.is_none() => {
                spec.numerical_aperture = float(value, parameter)?;
                Ok(true)
            }
            "wavelength" if spec.measured.is_none() => {
                spec.wavelength = float(value, parameter)?;
                Ok(true)
            }
            "immersion" if spec.measured.is_none() => {
                spec.immersion = float(value, parameter)?;
                Ok(true)
            }
            "sample" if spec.measured.is_none() => {
                spec.sample = float(value, parameter)?;
                Ok(true)
            }
            "depth" if spec.measured.is_none() => {
                spec.depth = float(value, parameter)?;
                Ok(true)
            }
            _ => Ok(false),
        },
        DerivedSpec::Smooth(spec) if parameter == "sigma" => {
            spec.sigma = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Threshold(spec) if parameter == "threshold" => {
            spec.threshold = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Median(spec) if parameter == "radius" => {
            spec.radius = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Morphology(spec) if parameter == "radius" => {
            spec.radius = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Enhance(spec) if parameter == "sigma" => {
            spec.sigma = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Background(spec) if parameter == "radius" => {
            spec.radius = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Linear(spec) if parameter == "offset" => {
            spec.offset = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Plugin(spec) => {
            let Some(rest) = parameter
                .strip_prefix("param[")
                .and_then(|rest| rest.strip_suffix(']'))
            else {
                return Ok(false);
            };
            let Ok(index) = rest.parse::<usize>() else {
                return Ok(false);
            };
            let Some(slot) = spec.params.get_mut(index) else {
                return Ok(false);
            };
            *slot = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::PixelClassifier(spec) if parameter == "sigma" => {
            let Some(sigma) = spec.sigma.as_mut() else {
                return Ok(false);
            };
            *sigma = float(value, parameter)?;
            Ok(true)
        }
        DerivedSpec::Distance(spec) if parameter == "max_distance" => {
            let distance = float(value, parameter)?;
            spec.max_distance = distance;
            spec.intensity[1] = distance;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn source_detail(source: &SourceSpec) -> String {
    match source {
        SourceSpec::Spots { channel, .. } => format!("spots · {channel}"),
        SourceSpec::Surfaces { channel, .. } => format!("surfaces · {channel}"),
        SourceSpec::Filaments { channel, .. } => format!("filaments · {channel}"),
        SourceSpec::Cells {
            channel,
            seed_source,
            ..
        } => format!("cells · {channel} · from {seed_source}"),
        SourceSpec::Segments { channel, .. } => format!("segments · {channel}"),
        SourceSpec::Labels { label } => format!("labels · {label}"),
        SourceSpec::External { file } => format!("objects · {file}"),
        SourceSpec::Localizations { channel, file, .. } => {
            format!("localizations · {channel} · {file}")
        }
        SourceSpec::FrameLocalizations {
            channel, diameter, ..
        } => format!("localizations · {channel} · {diameter:.0} nm"),
        SourceSpec::Empty { object, channel } => format!("{object} · {channel}"),
        SourceSpec::Filtered { source, .. } => format!("filtered from {source}"),
        SourceSpec::Copy { source } => format!("copy of {source}"),
        SourceSpec::Edited { source, .. } => format!("edited from {source}"),
        SourceSpec::FilamentEdited { source, .. } => format!("filament edit of {source}"),
        SourceSpec::Spines { source, .. } => format!("spines from {source}"),
        SourceSpec::SpotEdited { source, .. } => format!("spot edit of {source}"),
        SourceSpec::Masked { source, .. } => format!("masked from {source}"),
        SourceSpec::Transformed { source, plugin, .. } => format!("{plugin} from {source}"),
        SourceSpec::Merged { parts } => {
            let names = parts
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            format!("merged from {names}")
        }
        SourceSpec::Boolean {
            operator,
            left,
            right,
        } => format!("{} of {left} and {right}", operator.label()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_SETS: &str = r#"
[[sets]]
key = "spots-a"
name = "Spots A"
color = [1.0, 0.5, 0.0]

[sets.source]
kind = "spots"
channel = "Channel 1"
diameter = 2.0
contrast = 0.1

[[sets]]
key = "spots-b"
name = "Spots B"
color = [0.0, 0.5, 1.0]

[sets.source]
kind = "spots"
channel = "Channel 1"
diameter = 3.0
contrast = 0.2
"#;

    #[test]
    fn workflow_disables_steps_and_overrides_parameters() {
        let protocol = Protocol::from_toml(TWO_SETS).unwrap();
        let workflow = protocol.workflow();
        assert_eq!(workflow.len(), 2);
        assert_eq!(workflow[0].id, "set:spots-a");
        assert!(workflow.iter().all(|step| step.enabled));
        let updated = protocol
            .clone()
            .with_parameter("set:spots-a", "diameter", 4.5)
            .unwrap();
        let diameter = updated.workflow()[0]
            .parameters
            .iter()
            .find(|parameter| parameter.name == "diameter")
            .unwrap()
            .value;
        assert_eq!(diameter, 4.5);
        assert!(
            updated
                .clone()
                .with_parameter("set:spots-a", "diameter", f64::NAN)
                .is_err()
        );
        let disabled = updated
            .clone()
            .with_step_enabled("set:spots-b", false)
            .unwrap();
        assert!(!disabled.workflow()[1].enabled);
        assert_eq!(disabled.effective().unwrap().sets().len(), 1);
        assert_ne!(disabled.digest(), updated.digest());
        let parsed = Protocol::from_toml(&disabled.to_toml().unwrap()).unwrap();
        assert_eq!(parsed, disabled);
        let restored = disabled
            .clone()
            .with_step_enabled("set:spots-b", true)
            .unwrap();
        assert_eq!(restored.effective().unwrap().sets().len(), 2);
        assert!(disabled.with_step_enabled("set:missing", false).is_err());
    }
}
