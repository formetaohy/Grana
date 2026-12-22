use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Detail(String),
    #[error("the recipe step {index}: {detail}")]
    Step { index: usize, detail: String },
}

impl Error {
    pub(crate) fn detail(detail: impl Into<String>) -> Self {
        Self::Detail(detail.into())
    }

    pub(crate) fn step(index: usize, detail: impl Into<String>) -> Self {
        Self::Step {
            index,
            detail: detail.into(),
        }
    }
}
