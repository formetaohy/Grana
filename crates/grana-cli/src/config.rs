use crate::Error;
use crate::command::{ConfigCommand, S3Command};

pub(crate) fn run(command: ConfigCommand) -> Result<String, Error> {
    match command {
        ConfigCommand::Show => show(),
        ConfigCommand::S3 { command } => s3(command),
    }
}

fn show() -> Result<String, Error> {
    let data = grana_dir::data().ok_or_else(|| Error::failed("no data directory is assigned"))?;
    let cache =
        grana_dir::cache().ok_or_else(|| Error::failed("no cache directory is assigned"))?;
    let s3 = grana_net::s3::Config::load();
    let mut output = format!("data {}\ncache {}\n", data.display(), cache.display());
    if s3.ready() {
        let endpoint = match s3.endpoint.trim().is_empty() {
            true => String::new(),
            false => format!(" endpoint={}", s3.endpoint.trim()),
        };
        let region = match s3.region.trim().is_empty() {
            true => String::new(),
            false => format!(" region={}", s3.region.trim()),
        };
        output.push_str(&format!("s3 on{endpoint}{region}\n"));
    } else {
        output.push_str("s3 off\n");
    }
    Ok(output)
}

fn s3(command: S3Command) -> Result<String, Error> {
    match command {
        S3Command::Set {
            endpoint,
            region,
            access_key,
            secret_key,
            session_token,
        } => {
            let config = grana_net::s3::Config {
                endpoint,
                region,
                access_key,
                secret_key,
                session_token: session_token.filter(|token| !token.trim().is_empty()),
            };
            if !config.ready() {
                return Err(Error::invalid_hint(
                    "s3 needs non-empty endpoint, region, access key and secret key",
                    "pass --endpoint, --region, --access-key and --secret-key",
                ));
            }
            config.save().map_err(Error::failed)?;
            Ok("saved\n".to_string())
        }
        S3Command::Clear => {
            grana_net::s3::Config::default()
                .save()
                .map_err(Error::failed)?;
            Ok("cleared\n".to_string())
        }
    }
}
