mod chart;
mod comparison;
pub mod copy;
mod interaction;
mod plate;
mod quality;
pub mod share;
mod significance;
mod slot;

pub use chart::{Axis, Charted, Request, chart, group_names, pages, set_names};
pub use comparison::{
    Comparison, ComparisonFrame, ComparisonReport, ComparisonSample, comparison, comparison_frames,
    comparison_of, conflicts, samples,
};
pub use interaction::{Interaction, all as interactions, table as interaction_table};
pub use plate::{PlateSample, table as plate_table};
pub use quality::{
    FrameValue, Metric, Quality, QualityDataset, QualityFrame, QualityInput, Summary, keys,
    of as quality_of, table,
};
pub use share::{BatchRecord, BatchReport, batch_html};
pub use significance::{Significance, all as tests, frames, table as significance_table};
