mod ctc;
mod error;
mod mask;
mod segmentation;

pub use ctc::{
    CtcEvaluation, SegEvaluation, evaluate as evaluate_ctc, evaluate_seg_only, looks_like_ctc,
};
pub use error::Error;
pub use mask::{Mask, MaskSource, open as open_masks, open_at as open_masks_at};
pub use segmentation::{MaskEvaluation, MaskMetrics, evaluate_masks, evaluate_sources};
