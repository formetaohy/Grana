use crate::Error;
use crate::command::ValidateArgs;

pub(crate) fn run(arguments: ValidateArgs) -> Result<String, Error> {
    let protocol = grana_protocol::Protocol::read(&arguments.protocol)?;
    Ok(format!(
        "ok {}\n{}\n",
        protocol.digest(),
        protocol.summary()
    ))
}
