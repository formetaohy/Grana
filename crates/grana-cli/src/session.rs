use crate::Error;
use crate::command::SessionArgs;

pub(crate) fn run(arguments: SessionArgs) -> Result<String, Error> {
    let series = arguments.series.unwrap_or(0);
    let path =
        crate::driver::run(&arguments.input, series, &arguments.script).map_err(Error::failed)?;
    Ok(format!("{}\n", path.display()))
}
