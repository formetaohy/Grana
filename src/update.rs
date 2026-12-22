use crate::Error;

pub(crate) fn run(check: bool) -> Result<String, Error> {
    if check {
        let current = crate::app::update::current();
        return Ok(match crate::app::update::check()? {
            Some(latest) => format!("update available: {latest} (current {current})\n"),
            None => format!("up to date: {current}\n"),
        });
    }
    match crate::app::update::run().map_err(Error::Update)? {
        crate::app::update::Outcome::UpToDate(version) => Ok(format!("up to date: {version}\n")),
        crate::app::update::Outcome::Updated { from, to } => {
            Ok(format!("updated: {from} -> {to}\n"))
        }
    }
}
