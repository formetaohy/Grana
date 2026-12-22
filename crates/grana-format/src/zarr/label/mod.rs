mod read;
mod write;

pub(crate) use read::read_at;
pub use read::{Label, Labels, archive_names, read_archive};
pub use write::{
    ArchiveSpec, LabelSpec, Written, write, write_archive, write_group as write_group_labels,
};
pub(crate) use write::{Dtype, write_index, write_inside};
