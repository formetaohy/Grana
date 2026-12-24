use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::app::bench::report::{BenchReport, CheckOutcome, Thresholds, check};

const FORMAT: u32 = 1;

fn default_one() -> usize {
    1
}

fn default_two() -> usize {
    2
}

fn default_cache_entries() -> usize {
    64
}

fn default_cache_payload() -> usize {
    4096
}

fn default_cache_workers() -> usize {
    4
}

fn default_objects() -> usize {
    6
}

fn default_iterations() -> u32 {
    10
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Projection {
    Maximum,
    Blend,
    Shading,
    Additive,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Direct,
    Http,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Convention {
    Neurological,
    Radiological,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlateLayout {
    Well,
    Field,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub format: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, rename = "scenario")]
    pub scenarios: Vec<Scenario>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Scenario {
    Render(RenderScenario),
    Analyze(AnalyzeScenario),
    Stitch(StitchScenario),
    Deconvolve(DeconvolveScenario),
    Cache(CacheScenario),
    HttpCache(HttpCacheScenario),
    S3(S3Scenario),
}

impl Scenario {
    pub fn name(&self) -> &str {
        match self {
            Self::Render(scenario) => &scenario.name,
            Self::Analyze(scenario) => &scenario.name,
            Self::Stitch(scenario) => &scenario.name,
            Self::Deconvolve(scenario) => &scenario.name,
            Self::Cache(scenario) => &scenario.name,
            Self::HttpCache(scenario) => &scenario.name,
            Self::S3(scenario) => &scenario.name,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderScenario {
    pub name: String,
    pub input: String,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub layout: Option<PlateLayout>,
    #[serde(default)]
    pub well: Vec<String>,
    #[serde(default)]
    pub field: Option<usize>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub series: Option<usize>,
    #[serde(default)]
    pub frame: Option<u32>,
    #[serde(default)]
    pub transparent: bool,
    #[serde(default)]
    pub projection: Option<Projection>,
    #[serde(default)]
    pub convention: Option<Convention>,
    #[serde(default)]
    pub transport: Transport,
    #[serde(default)]
    pub params: Option<PathBuf>,
    #[serde(default)]
    pub reference: Option<PathBuf>,
    #[serde(default = "default_one")]
    pub repeats: usize,
    #[serde(default)]
    pub budget: Option<u64>,
    #[serde(default)]
    pub budgets: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalyzeScenario {
    pub name: String,
    pub protocol: PathBuf,
    pub datasets: String,
    #[serde(default)]
    pub jobs: Option<usize>,
    #[serde(default = "default_two")]
    pub repeats: usize,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub select: Vec<String>,
    #[serde(default)]
    pub golden: Option<PathBuf>,
    #[serde(default)]
    pub reference: Option<PathBuf>,
    #[serde(default)]
    pub artifact: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StitchScenario {
    pub name: String,
    pub folder: String,
    pub grid: String,
    #[serde(default)]
    pub channel: usize,
    #[serde(default)]
    pub series: usize,
    #[serde(default = "default_one")]
    pub repeats: usize,
    #[serde(default)]
    pub scene: bool,
    #[serde(default)]
    pub reference: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeconvolveScenario {
    pub name: String,
    pub xml: String,
    #[serde(default)]
    pub channel: Vec<String>,
    #[serde(default)]
    pub psf: Vec<String>,
    #[serde(default)]
    pub na: Vec<String>,
    #[serde(default)]
    pub wavelength: Vec<String>,
    #[serde(default)]
    pub immersion: Vec<String>,
    #[serde(default)]
    pub sample: Vec<String>,
    #[serde(default)]
    pub depth: Vec<String>,
    #[serde(default = "default_iterations")]
    pub iterations: u32,
    #[serde(default)]
    pub tikhonov: f32,
    #[serde(default)]
    pub gpu_budget: Option<u64>,
    #[serde(default)]
    pub memory_budget: Option<u64>,
    #[serde(default)]
    pub jobs: Option<usize>,
    #[serde(default)]
    pub scene: bool,
    #[serde(default)]
    pub reference: Option<PathBuf>,
    #[serde(default)]
    pub reference_channel: usize,
    #[serde(default)]
    pub output_channel: usize,
    #[serde(default)]
    pub expect_optics: Vec<String>,
    #[serde(default)]
    pub expect_budget_shrinks: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheScenario {
    pub name: String,
    #[serde(default = "default_cache_entries")]
    pub entries: usize,
    #[serde(default = "default_cache_payload")]
    pub payload_bytes: usize,
    #[serde(default = "default_cache_workers")]
    pub workers: usize,
    #[serde(default = "default_one")]
    pub repeats: usize,
    #[serde(default)]
    pub budget_bytes: Option<u64>,
    #[serde(default)]
    pub retain_bytes: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpCacheScenario {
    pub name: String,
    pub input: String,
    #[serde(default)]
    pub object: Option<String>,
    #[serde(default = "default_cache_workers")]
    pub workers: usize,
    #[serde(default = "default_objects")]
    pub objects: usize,
    #[serde(default = "default_one")]
    pub repeats: usize,
    #[serde(default)]
    pub body_limit: Option<u64>,
    #[serde(default)]
    pub range_limit: Option<u64>,
    #[serde(default)]
    pub range_count: Option<usize>,
    #[serde(default)]
    pub entry_limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct S3Scenario {
    pub name: String,
    pub input: String,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default = "default_two")]
    pub page_size: usize,
    #[serde(default = "default_one")]
    pub repeats: usize,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub frame: Option<u32>,
}

impl Suite {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        let suite = toml::from_str::<Self>(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
        suite
            .validate()
            .map_err(|error| format!("invalid suite {}: {error}", path.display()))?;
        Ok(suite)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!(
                "format {} is not supported; expected {FORMAT}",
                self.format
            ));
        }
        if self.scenarios.is_empty() {
            return Err("the suite lists no scenario".to_string());
        }
        let mut names = BTreeSet::new();
        for scenario in &self.scenarios {
            let name = scenario.name();
            if name.trim().is_empty() || name != name.trim() {
                return Err("a scenario name is empty or padded".to_string());
            }
            if !names.insert(name.to_string()) {
                return Err(format!("the scenario {name} is listed twice"));
            }
            match scenario {
                Scenario::Render(render) => {
                    if render.input.trim().is_empty() {
                        return Err(format!("the scenario {name} has an empty input"));
                    }
                    if let Some(output) = render.output.as_deref() {
                        let path = Path::new(output);
                        if output.trim().is_empty()
                            || path.is_absolute()
                            || path.components().any(|component| {
                                !matches!(component, std::path::Component::Normal(_))
                            })
                        {
                            return Err(format!(
                                "the scenario {name} names an invalid relative output `{output}`"
                            ));
                        }
                    }
                    if render.well.iter().any(|well| well.trim().is_empty()) {
                        return Err(format!("the scenario {name} lists an empty well filter"));
                    }
                    if render.layout.is_some()
                        && render.output.as_deref().is_some_and(|output| {
                            !matches!(
                                Path::new(output)
                                    .extension()
                                    .and_then(|extension| extension.to_str())
                                    .map(str::to_ascii_lowercase)
                                    .as_deref(),
                                Some("png" | "svg" | "pdf")
                            )
                        })
                    {
                        return Err(format!(
                            "the scenario {name} renders a plate overview into png, svg or pdf"
                        ));
                    }
                    if (render.layout.is_some()
                        || !render.well.is_empty()
                        || render.field.is_some())
                        && render.series.is_some()
                    {
                        return Err(format!(
                            "the scenario {name} combines a plate overview with a series"
                        ));
                    }
                    if render.width == Some(0) || render.height == Some(0) {
                        return Err(format!(
                            "the scenario {name} needs positive width and height"
                        ));
                    }
                    if render.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if render.budget == Some(0) || render.budgets.contains(&0) {
                        return Err(format!("the scenario {name} lists a zero texture budget"));
                    }
                    if render
                        .reference
                        .as_deref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} names an empty reference image"
                        ));
                    }
                }
                Scenario::Analyze(analyze) => {
                    if analyze.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if analyze.jobs == Some(0) {
                        return Err(format!("the scenario {name} needs a positive job count"));
                    }
                    if analyze
                        .group
                        .as_deref()
                        .is_some_and(|group| group.trim().trim_matches('/').is_empty())
                    {
                        return Err(format!("the scenario {name} names an empty group"));
                    }
                    if analyze.select.iter().any(|path| path.trim().is_empty()) {
                        return Err(format!("the scenario {name} lists an empty selection path"));
                    }
                    if analyze
                        .golden
                        .as_deref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        return Err(format!("the scenario {name} names an empty golden file"));
                    }
                    if analyze
                        .reference
                        .as_deref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} names an empty reference image"
                        ));
                    }
                    if analyze.reference.is_some()
                        && analyze
                            .artifact
                            .as_deref()
                            .is_none_or(|artifact| artifact.trim().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} names a reference image without an artifact path"
                        ));
                    }
                    if analyze.reference.is_none() && analyze.artifact.is_some() {
                        return Err(format!(
                            "the scenario {name} names an artifact without a reference image"
                        ));
                    }
                }
                Scenario::Stitch(stitch) => {
                    if stitch.folder.trim().is_empty() {
                        return Err(format!("the scenario {name} has an empty folder"));
                    }
                    if stitch.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if stitch
                        .reference
                        .as_deref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} names an empty reference image"
                        ));
                    }
                    if stitch.reference.is_some() && !stitch.scene {
                        return Err(format!(
                            "the scenario {name} names a reference image without scene"
                        ));
                    }
                }
                Scenario::Deconvolve(deconvolve) => {
                    if deconvolve.xml.trim().is_empty() {
                        return Err(format!("the scenario {name} has an empty xml"));
                    }
                    if !(1..=1000).contains(&deconvolve.iterations)
                        || !deconvolve.tikhonov.is_finite()
                        || deconvolve.tikhonov < 0.0
                    {
                        return Err(format!(
                            "the scenario {name} needs 1 to 1000 iterations and finite non-negative damping"
                        ));
                    }
                    if deconvolve.gpu_budget == Some(0) || deconvolve.memory_budget == Some(0) {
                        return Err(format!("the scenario {name} lists a zero budget"));
                    }
                    if deconvolve.jobs.is_some_and(|jobs| !(1..=8).contains(&jobs)) {
                        return Err(format!("the scenario {name} needs between 1 and 8 jobs"));
                    }
                    if deconvolve
                        .expect_optics
                        .iter()
                        .any(|text| text.trim().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} lists empty optics expectations"
                        ));
                    }
                    if deconvolve
                        .reference
                        .as_deref()
                        .is_some_and(|path| path.as_os_str().is_empty())
                    {
                        return Err(format!(
                            "the scenario {name} names an empty reference volume"
                        ));
                    }
                }
                Scenario::Cache(cache) => {
                    if cache.entries == 0 {
                        return Err(format!("the scenario {name} needs at least one entry"));
                    }
                    if cache.payload_bytes == 0 {
                        return Err(format!("the scenario {name} needs a positive payload size"));
                    }
                    if cache.workers == 0 || cache.workers > 64 {
                        return Err(format!(
                            "the scenario {name} needs between 1 and 64 cache workers"
                        ));
                    }
                    if cache.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if cache.budget_bytes == Some(0) || cache.retain_bytes == Some(0) {
                        return Err(format!("the scenario {name} lists a zero cache byte bound"));
                    }
                    if let (Some(budget), Some(retain)) = (cache.budget_bytes, cache.retain_bytes)
                        && retain > budget
                    {
                        return Err(format!(
                            "the scenario {name} retains more cache bytes than its budget"
                        ));
                    }
                }
                Scenario::HttpCache(cache) => {
                    if cache.input.trim().is_empty() {
                        return Err(format!("the scenario {name} has an empty input"));
                    }
                    if cache.workers == 0 || cache.workers > 64 {
                        return Err(format!(
                            "the scenario {name} needs between 1 and 64 workers"
                        ));
                    }
                    if cache.objects < 3 {
                        return Err(format!(
                            "the scenario {name} needs at least three objects for eviction"
                        ));
                    }
                    if cache.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if cache.body_limit == Some(0)
                        || cache.range_limit == Some(0)
                        || cache.range_count == Some(0)
                        || cache.entry_limit == Some(0)
                    {
                        return Err(format!("the scenario {name} lists a zero cache bound"));
                    }
                }
                Scenario::S3(s3) => {
                    if s3.input.trim().is_empty() {
                        return Err(format!("the scenario {name} has an empty input"));
                    }
                    if s3.page_size < 2 {
                        return Err(format!(
                            "the scenario {name} needs a page size of at least two"
                        ));
                    }
                    if s3.repeats == 0 {
                        return Err(format!("the scenario {name} needs at least one repeat"));
                    }
                    if s3.width == Some(0) || s3.height == Some(0) {
                        return Err(format!(
                            "the scenario {name} needs positive width and height"
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub name: String,
    pub report: BenchReport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SuiteReport {
    pub format: u32,
    pub name: String,
    pub machine: String,
    #[serde(default, rename = "scenario")]
    pub scenarios: Vec<ScenarioReport>,
}

impl SuiteReport {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            format: FORMAT,
            name: name.into(),
            machine: crate::app::bench::baseline::machine_class(),
            scenarios: Vec::new(),
        }
    }

    pub fn push(&mut self, name: impl Into<String>, report: BenchReport) {
        self.scenarios.push(ScenarioReport {
            name: name.into(),
            report,
        });
    }

    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string_pretty(self).map_err(|error| error.to_string())
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        let suite = toml::from_str::<Self>(text).map_err(|error| error.to_string())?;
        if suite.format != FORMAT {
            return Err(format!(
                "suite report format {} is not supported; expected {FORMAT}",
                suite.format
            ));
        }
        Ok(suite)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
        Self::from_toml(&text)
            .map_err(|error| format!("failed to parse {}: {error}", path.display()))
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let text = self.to_toml()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, text)
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }
}

pub struct ScenarioCheck {
    pub scenario: String,
    pub outcome: CheckOutcome,
}

pub struct SuiteCheckOutcome {
    pub scenarios: Vec<ScenarioCheck>,
}

impl SuiteCheckOutcome {
    pub fn checked(&self) -> usize {
        self.scenarios
            .iter()
            .map(|scenario| scenario.outcome.checked)
            .sum()
    }

    pub fn failed(&self) -> usize {
        self.scenarios
            .iter()
            .map(|scenario| scenario.outcome.failed())
            .sum()
    }

    pub fn skipped(&self) -> usize {
        self.scenarios
            .iter()
            .map(|scenario| scenario.outcome.skipped.len())
            .sum()
    }

    pub fn ok(&self) -> bool {
        self.failed() == 0
    }
}

pub enum CheckedReport {
    Single(CheckOutcome),
    Suite(SuiteCheckOutcome),
}

pub fn check_suite(
    suite: &SuiteReport,
    thresholds: &Thresholds,
) -> Result<SuiteCheckOutcome, String> {
    if suite.scenarios.is_empty() {
        return Err("the suite report holds no scenario".to_string());
    }
    let mut scenarios = Vec::with_capacity(suite.scenarios.len());
    for scenario in &suite.scenarios {
        let outcome = check(&scenario.report, thresholds)
            .map_err(|error| format!("scenario {}: {error}", scenario.name))?;
        scenarios.push(ScenarioCheck {
            scenario: scenario.name.clone(),
            outcome,
        });
    }
    Ok(SuiteCheckOutcome { scenarios })
}

pub fn check_text(text: &str, thresholds: &Thresholds) -> Result<CheckedReport, String> {
    let value = toml::from_str::<toml::Value>(text)
        .map_err(|error| format!("failed to parse benchmark report: {error}"))?;
    let suite = value.get("format").is_some() || value.get("scenario").is_some();
    if suite {
        let suite = SuiteReport::from_toml(text)?;
        Ok(CheckedReport::Suite(check_suite(&suite, thresholds)?))
    } else {
        let report = BenchReport::from_toml(text)?;
        Ok(CheckedReport::Single(check(&report, thresholds)?))
    }
}
