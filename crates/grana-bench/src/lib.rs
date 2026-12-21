mod baseline;
mod bricks;
mod cache;
mod http;
mod httpcache;
mod report;
mod s3;
mod suite;

pub use baseline::{BaselineStore, Stored, machine_class};
pub use bricks::{Config, Quantiles, Report, Run, run};
pub use cache::run as run_cache;
pub use http::LocalServer;
pub use httpcache::run as run_http_cache;
pub use report::{
    BenchReport, BenchRun, Better, CheckOutcome, CompareOutcome, Metric, NewMetric, Regression,
    SkippedCheck, ThresholdCheck, ThresholdViolation, Thresholds, check, compare,
};
pub use s3::LocalS3;
pub use suite::{
    AnalyzeScenario, CacheScenario, CheckedReport, Convention, DeconvolveScenario,
    HttpCacheScenario, PlateLayout, Projection, RenderScenario, S3Scenario, Scenario,
    ScenarioCheck, ScenarioReport, StitchScenario, Suite, SuiteCheckOutcome, SuiteReport,
    Transport, check_suite, check_text,
};
