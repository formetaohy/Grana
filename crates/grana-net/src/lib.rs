mod client;
mod error;
mod meter;
pub mod s3;
mod target;

pub use client::{Client, Fetch, Listed, Presence, Span};
pub fn persist() {
    Client::persist();
}
pub use error::Error;
pub use meter::Transfer;
pub use target::Target;
