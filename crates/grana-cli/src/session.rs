use serde::Serialize;

use crate::Error;
use crate::command::SessionArgs;
use crate::output::Reply;

#[derive(Serialize)]
struct SessionResult {
    output: String,
}

pub(crate) fn run(arguments: SessionArgs) -> Result<Reply, Error> {
    let path = crate::driver::run(&arguments.input, &arguments.script).map_err(Error::failed)?;
    let output = path.display().to_string();
    let text = format!("{output}\n");
    Reply::new(text, SessionResult { output })
}
