mod baseline;
mod bricks;
mod report;
mod suite;

pub use baseline::{BaselineStore, Stored, machine_class};
pub use bricks::{Config, Quantiles, Report, Run, run};
pub use report::{
    BenchReport, BenchRun, Better, Comparison, Metric, ThresholdCheck, Thresholds, check, compare,
};
pub use suite::{
    AnalyzeScenario, Projection, RenderScenario, Scenario, ScenarioReport, StitchScenario, Suite,
    SuiteReport, check_suite, check_text,
};
