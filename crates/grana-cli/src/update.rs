use crate::Error;

pub(crate) fn run(check: bool) -> Result<String, Error> {
    if check {
        let current = grana_update::current();
        return Ok(match grana_update::check()? {
            Some(latest) => format!("update available: {latest} (current {current})\n"),
            None => format!("up to date: {current}\n"),
        });
    }
    match grana_update::run().map_err(Error::Update)? {
        grana_update::Outcome::UpToDate(version) => Ok(format!("up to date: {version}\n")),
        grana_update::Outcome::Updated { from, to } => Ok(format!("updated: {from} -> {to}\n")),
    }
}
