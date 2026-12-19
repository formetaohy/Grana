use grana_event::{Control as Input, Stream};

use crate::Error;
use crate::command::SessionArgs;

pub(crate) fn run(arguments: SessionArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let series = arguments.series.unwrap_or(0);
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start(format!(
        "session {} {}",
        arguments.input,
        arguments.script.display()
    ));
    match crate::driver::run(
        &arguments.input,
        series,
        &arguments.script,
        &mut stream,
        &mut input,
    ) {
        Ok(path) => {
            if let Some(folder) = path.parent() {
                grana_artifact::record_path("session", folder)
                    .map_err(|error| Error::failed(format!("the session finished but {error}")))?;
            }
            stream.done(false);
            stream.line(format!("{}\n", path.display()));
            Ok(stream.finish())
        }
        Err(detail) => {
            if input.cancelled() {
                stream.done(true);
            } else {
                stream.failed(&detail);
            }
            Err(match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            })
        }
    }
}
