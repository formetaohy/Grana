mod read;
mod write;

pub(crate) use read::read_at;
pub use read::{Label, Labels};
pub(crate) use write::{Dtype, write_index, write_inside};
pub use write::{LabelSpec, Written, write, write_group as write_group_labels};
