use crate::Error;
use crate::command::SessionArgs;

pub(crate) fn run(arguments: SessionArgs) -> Result<String, Error> {
    let path = crate::driver::run(&arguments.input, &arguments.script).map_err(Error::failed)?;
    Ok(format!("{}\n", path.display()))
}
