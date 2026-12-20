mod baseline;
mod bricks;
mod cache;
mod http;
mod report;
mod suite;

pub use baseline::{BaselineStore, Stored, machine_class};
pub use bricks::{Config, Quantiles, Report, Run, run};
pub use cache::run as run_cache;
pub use http::LocalServer;
pub use report::{
    BenchReport, BenchRun, Better, Comparison, Metric, ThresholdCheck, Thresholds, check, compare,
};
pub use suite::{
    AnalyzeScenario, CacheScenario, Convention, Projection, RenderScenario, Scenario,
    ScenarioReport, StitchScenario, Suite, SuiteReport, Transport, check_suite, check_text,
};
