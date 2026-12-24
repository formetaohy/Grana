use crate::command::{ConfigCommand, S3Command};
use crate::{Code, Error};

pub(crate) fn run(command: ConfigCommand) -> Result<String, Error> {
    match command {
        ConfigCommand::Show => show(),
        ConfigCommand::S3 { command } => s3(command),
    }
}

fn show() -> Result<String, Error> {
    let data = grana_base::dir::data().ok_or_else(|| {
        Error::hinted(
            "no data directory is assigned",
            "set APPDATA (Windows) or XDG_DATA_HOME (Unix) to a writable directory; run grana doctor",
        )
        .coded(Code::Input)
    })?;
    let cache = grana_base::dir::cache().ok_or_else(|| {
        Error::hinted(
            "no cache directory is assigned",
            "set LOCALAPPDATA (Windows) or XDG_CACHE_HOME (Unix) to a writable directory; run grana doctor",
        )
        .coded(Code::Input)
    })?;
    let s3 = grana_net::s3::Config::load();
    let mut output = format!(
        "config\n  data {}\n  cache {}\n",
        data.display(),
        cache.display()
    );
    if s3.ready() {
        output.push_str("  s3 on");
        if !s3.endpoint.trim().is_empty() {
            output.push_str(&format!(" {}", s3.endpoint.trim()));
        }
        if !s3.region.trim().is_empty() {
            output.push_str(&format!(" {}", s3.region.trim()));
        }
        output.push('\n');
    } else if s3.anonymous() {
        output.push_str("  s3 anonymous");
        if !s3.endpoint.trim().is_empty() {
            output.push_str(&format!(" {}", s3.endpoint.trim()));
        }
        if !s3.region.trim().is_empty() {
            output.push_str(&format!(" {}", s3.region.trim()));
        }
        output.push('\n');
    } else {
        output.push_str("  s3 off\n");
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
                access_key: access_key.unwrap_or_default(),
                secret_key: secret_key.unwrap_or_default(),
                session_token: session_token.filter(|token| !token.trim().is_empty()),
            };
            if config.incomplete() || (!config.ready() && !config.anonymous()) {
                return Err(Error::invalid_hint(
                    "s3 needs an endpoint and region; private buckets also need both access and secret keys",
                    "pass --endpoint and --region, plus --access-key and --secret-key for private buckets",
                ));
            }
            config.save().map_err(|detail| {
                Error::hinted(
                    format!("failed to save s3 credentials: {detail}"),
                    "check the config directory write permission",
                )
                .coded(Code::Output)
            })?;
            Ok("s3 saved\n".to_string())
        }
        S3Command::Clear => {
            grana_net::s3::Config::default().save().map_err(|detail| {
                Error::hinted(
                    format!("failed to clear s3 credentials: {detail}"),
                    "check the config directory write permission",
                )
                .coded(Code::Output)
            })?;
            Ok("s3 cleared\n".to_string())
        }
    }
}
