use serde::Serialize;

use crate::Error;
use crate::command::{ConfigCommand, S3Command};
use crate::output::Reply;

#[derive(Serialize)]
struct S3View {
    configured: bool,
    endpoint: Option<String>,
    region: Option<String>,
}

impl S3View {
    fn of(config: &grana_net::s3::Config) -> Self {
        let configured = config.ready();
        Self {
            configured,
            endpoint: (!config.endpoint.trim().is_empty()).then(|| config.endpoint.clone()),
            region: (!config.region.trim().is_empty()).then(|| config.region.clone()),
        }
    }
}

#[derive(Serialize)]
struct ConfigView {
    data: String,
    cache: String,
    s3: S3View,
}

#[derive(Serialize)]
struct S3Reply {
    s3: S3View,
}

pub(crate) fn run(command: ConfigCommand) -> Result<Reply, Error> {
    match command {
        ConfigCommand::Show => show(),
        ConfigCommand::S3 { command } => s3(command),
    }
}

fn show() -> Result<Reply, Error> {
    let data = grana_dir::data().ok_or_else(|| Error::failed("no data directory is assigned"))?;
    let cache =
        grana_dir::cache().ok_or_else(|| Error::failed("no cache directory is assigned"))?;
    let s3 = grana_net::s3::Config::load();
    let view = ConfigView {
        data: data.display().to_string(),
        cache: cache.display().to_string(),
        s3: S3View::of(&s3),
    };
    let mut text = format!(
        "data {}\ncache {}\ns3 {}\n",
        view.data,
        view.cache,
        if view.s3.configured {
            "configured"
        } else {
            "unconfigured"
        }
    );
    if view.s3.configured {
        if let Some(endpoint) = &view.s3.endpoint {
            text.push_str(&format!("endpoint {endpoint}\n"));
        }
        if let Some(region) = &view.s3.region {
            text.push_str(&format!("region {region}\n"));
        }
    }
    Reply::new(text, view)
}

fn s3(command: S3Command) -> Result<Reply, Error> {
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
                return Err(Error::invalid(
                    "s3 credentials need a non-empty endpoint, region, access key and secret key",
                ));
            }
            config.save().map_err(Error::failed)?;
            let view = S3View::of(&config);
            Reply::new("saved s3 credentials\n", S3Reply { s3: view })
        }
        S3Command::Clear => {
            let config = grana_net::s3::Config::default();
            config.save().map_err(Error::failed)?;
            let view = S3View::of(&config);
            Reply::new("cleared s3 credentials\n", S3Reply { s3: view })
        }
    }
}
