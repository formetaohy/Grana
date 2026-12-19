mod app;
mod bricks;
mod capture;
mod capture_plan;
mod cli;
mod clipboard;
mod deconvolve;
mod driver;
mod listener;
mod preference;
pub mod render;
mod stitch;
mod surfaces;
mod synthesize;
mod window;

pub use app::Snapshot;
pub use cli::{
    batch, clear_cache, gui, projection, render as render_command, session_command, update_assist,
    viewer,
};
pub use deconvolve::command as deconvolve_command;
pub use stitch::command as stitch_command;
pub use surfaces::Traced;
pub use synthesize::command as synthesize_command;

pub fn install_remote() {
    grana_net::s3::install(preference::Preference::load().s3);
}
