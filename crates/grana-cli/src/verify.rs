use std::path::PathBuf;

use crate::command::VerifyArgs;
use crate::{Code, Error};

pub(crate) fn run(arguments: VerifyArgs) -> Result<String, Error> {
    let target = PathBuf::from(&arguments.path);
    let located = grana_artifact::locate(&target).map_err(|error| {
        Error::hinted(
            error.to_string(),
            "render, stitch, analyze, deconvolve, synthesize and project write a manifest beside the output",
        )
        .coded(Code::Input)
    })?;
    crate::artifact::report(&located, &target)
}
