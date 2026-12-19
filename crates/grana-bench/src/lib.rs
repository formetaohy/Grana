mod bricks;
mod report;

pub use bricks::{Config, Quantiles, Report, Run, run};
pub use report::{
    BenchReport, BenchRun, Better, Comparison, Metric, ThresholdCheck, Thresholds, check, compare,
};
