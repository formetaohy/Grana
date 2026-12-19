mod baseline;
mod bricks;
mod report;

pub use baseline::{BaselineStore, Stored, machine_class};
pub use bricks::{Config, Quantiles, Report, Run, run};
pub use report::{
    BenchReport, BenchRun, Better, Comparison, Metric, ThresholdCheck, Thresholds, check, compare,
};
