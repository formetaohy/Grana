use crate::Error;

pub(crate) fn run(check: bool) -> Result<String, Error> {
    if check {
        let current = grana_update::current();
        return Ok(match grana_update::check()? {
            Some(latest) => format!("update {latest}\n"),
            None => format!("up-to-date {current}\n"),
        });
    }
    grana_update::run().map_err(Error::Update)
}
