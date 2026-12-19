use crate::Error;
use crate::command::ValidateArgs;

pub(crate) fn run(arguments: ValidateArgs) -> Result<String, Error> {
    let protocol = grana_protocol::Protocol::read(&arguments.protocol)?;
    let mut output = format!("ok {}\n{}\n", protocol.digest(), protocol.summary());
    if let Some(base) = &arguments.base {
        let base = grana_protocol::Protocol::read(base)?;
        let changes = base.changes(&protocol);
        if changes.is_empty() {
            output.push_str("identical\n");
        } else {
            output.push_str(&format!("changes {}\n", changes.len()));
            output.push_str(&crate::protocol::change_lines(&changes));
        }
    }
    Ok(output)
}
