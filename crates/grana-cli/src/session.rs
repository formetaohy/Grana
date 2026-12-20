use grana_event::{Control as Input, Stream};

use crate::Error;
use crate::command::SessionArgs;

pub(crate) fn run(arguments: SessionArgs) -> Result<String, Error> {
    let events = arguments.events;
    let control = arguments.control;
    let series = arguments.series.unwrap_or(0);
    let (group, selection) = crate::selection::resolve(arguments.selection)?;
    let mut stream = Stream::new(events, control);
    let mut input = Input::new(control, grana_sync::Cancel::new());
    stream.start(format!(
        "session {} {}",
        arguments.input,
        arguments.script.display()
    ));
    match crate::driver::run(
        crate::driver::Target {
            input: &arguments.input,
            series,
            group: group.as_deref(),
            selection: &selection,
        },
        &arguments.script,
        &mut stream,
        &mut input,
        arguments.dry_run,
        arguments.resume,
    ) {
        Ok(crate::driver::SessionRun::Complete { path, fingerprint }) => {
            if let Some(folder) = path.parent() {
                grana_artifact::record_path_with("session", folder, Some(&fingerprint))
                    .map_err(|error| Error::failed(format!("the session finished but {error}")))?;
            }
            stream.done(false);
            stream.line(format!("{}\n", path.display()));
            Ok(stream.finish())
        }
        Ok(crate::driver::SessionRun::Planned(plan)) => Ok(plan.dry_run()),
        Ok(crate::driver::SessionRun::UpToDate(plan)) => Ok(plan.up_to_date()),
        Err(detail) => {
            let cancelled = input.cancelled();
            if cancelled {
                stream.done(true);
            } else {
                stream.failed(&detail);
            }
            let notes = match cancelled {
                true => Vec::new(),
                false => crate::driver::recovery_notes(&arguments.script),
            };
            let error = match stream.streaming() {
                true => Error::failed(detail),
                false => Error::failed_with(detail, stream.finish()),
            };
            Err(error.with_notes(notes))
        }
    }
}
