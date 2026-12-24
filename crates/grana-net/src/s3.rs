use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;

const FILE: &str = "remote.toml";

const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub secret_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
}

const DEFAULT_ENDPOINT: &str = "https://s3.amazonaws.com";

impl Config {
    pub fn ready(&self) -> bool {
        !self.endpoint.trim().is_empty()
            && !self.region.trim().is_empty()
            && !self.access_key.trim().is_empty()
            && !self.secret_key.trim().is_empty()
    }

    pub fn anonymous(&self) -> bool {
        self.access_key.trim().is_empty()
            && self.secret_key.trim().is_empty()
            && self
                .session_token
                .as_deref()
                .is_none_or(|token| token.trim().is_empty())
            && (!self.endpoint.trim().is_empty() || !self.region.trim().is_empty())
    }

    pub fn incomplete(&self) -> bool {
        if self.ready() || self.anonymous() {
            return false;
        }
        let addressed = !self.endpoint.trim().is_empty() || !self.region.trim().is_empty();
        let keyed = !self.access_key.trim().is_empty()
            || !self.secret_key.trim().is_empty()
            || self
                .session_token
                .as_deref()
                .is_some_and(|token| !token.trim().is_empty());
        addressed || keyed
    }

    pub fn load() -> Self {
        let Some(path) = storage() else {
            return Self::default();
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => return Self::default(),
        };
        toml::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let Some(path) = storage() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self)
            .map_err(|error| format!("failed to encode the remote account: {error}"))?;
        grana_file::write(&path, text.as_bytes())
            .map_err(|error| format!("failed to write {}: {error}", path.display()))
    }
}

fn storage() -> Option<PathBuf> {
    grana_base::dir::data().map(|root| root.join(FILE))
}

static CONFIG: OnceLock<Mutex<Option<Config>>> = OnceLock::new();

fn cell() -> &'static Mutex<Option<Config>> {
    CONFIG.get_or_init(|| Mutex::new(None))
}

pub fn install(config: Config) {
    *cell().lock().unwrap_or_else(|error| error.into_inner()) = Some(config);
}

pub fn configured() -> Config {
    if let Some(config) = cell()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
    {
        return config;
    }
    let config = Config::load();
    install(config.clone());
    config
}

pub(crate) fn parse_location(location: &str) -> Result<(String, String), Error> {
    let trimmed = location.trim();
    if trimmed
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(Error::Url {
            url: location.to_string(),
            detail: "the url carries whitespace".to_string(),
        });
    }
    let rest = trimmed.strip_prefix("s3://").ok_or_else(|| Error::Url {
        url: location.to_string(),
        detail: "the location is not an s3 url".to_string(),
    })?;
    let (bucket, key) = match rest.split_once('/') {
        Some((bucket, key)) => (bucket, key),
        None => (rest, ""),
    };
    if bucket.is_empty() {
        return Err(Error::Url {
            url: location.to_string(),
            detail: "the url names no bucket".to_string(),
        });
    }
    Ok((bucket.to_string(), key.to_string()))
}

pub(crate) struct Signed {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

fn timestamps() -> (String, String) {
    let now = time::OffsetDateTime::now_utc();
    let date = format!(
        "{:04}{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    );
    let stamp = format!(
        "{date}T{:02}{:02}{:02}Z",
        now.hour(),
        now.minute(),
        now.second()
    );
    (stamp, date)
}

pub(crate) fn request(
    config: &Config,
    method: &str,
    bucket: &str,
    key: &str,
    query: &[(&str, String)],
    extra: &[(&str, String)],
) -> Result<Signed, Error> {
    if config.ready() {
        return signed(config, method, bucket, key, query, extra);
    }
    if !config.incomplete() {
        return unsigned(config, bucket, key, query, extra);
    }
    Err(Error::S3 {
        detail:
            "the s3 storage configuration needs both keys or neither; run `grana config s3 set`"
                .to_string(),
    })
}

fn endpoint_of(config: &Config) -> String {
    let endpoint = config.endpoint.trim();
    if !endpoint.is_empty() {
        return endpoint.to_string();
    }
    let region = config.region.trim();
    if region.is_empty() {
        DEFAULT_ENDPOINT.to_string()
    } else {
        format!("https://s3.{region}.amazonaws.com")
    }
}

fn locate(
    endpoint: &str,
    bucket: &str,
    key: &str,
    query: &[(&str, String)],
) -> Result<(String, String, String, String), Error> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    let (scheme, rest) = if let Some(rest) = endpoint.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = endpoint.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Err(Error::S3 {
            detail: "the s3 endpoint is not an http or https url".to_string(),
        });
    };
    let (authority, base_path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err(Error::S3 {
            detail: "the s3 endpoint names no host".to_string(),
        });
    }
    let host = authority.to_ascii_lowercase();
    let mut uri = String::new();
    let base_path = base_path.trim_end_matches('/');
    if !base_path.is_empty() {
        uri.push_str(base_path);
    }
    uri.push('/');
    uri.push_str(&encode_segment(bucket));
    if !key.is_empty() {
        uri.push('/');
        uri.push_str(
            &key.split('/')
                .map(encode_segment)
                .collect::<Vec<_>>()
                .join("/"),
        );
    }
    let mut pairs = query
        .iter()
        .map(|(name, value)| (encode_segment(name), encode_segment(value)))
        .collect::<Vec<_>>();
    pairs.sort();
    let canonical_query = pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let url = format!(
        "{scheme}://{host}{uri}{}",
        if canonical_query.is_empty() {
            String::new()
        } else {
            format!("?{canonical_query}")
        }
    );
    Ok((url, host, uri, canonical_query))
}

fn unsigned(
    config: &Config,
    bucket: &str,
    key: &str,
    query: &[(&str, String)],
    extra: &[(&str, String)],
) -> Result<Signed, Error> {
    let (url, _, _, _) = locate(&endpoint_of(config), bucket, key, query)?;
    let headers = extra
        .iter()
        .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
        .collect();
    Ok(Signed { url, headers })
}

fn signed(
    config: &Config,
    method: &str,
    bucket: &str,
    key: &str,
    query: &[(&str, String)],
    extra: &[(&str, String)],
) -> Result<Signed, Error> {
    let (url, host, uri, canonical_query) = locate(&config.endpoint, bucket, key, query)?;
    let (amz_date, date_stamp) = timestamps();
    let payload = EMPTY_SHA256;
    let mut headers = vec![
        ("host".to_string(), host.clone()),
        ("x-amz-content-sha256".to_string(), payload.to_string()),
        ("x-amz-date".to_string(), amz_date.clone()),
    ];
    if let Some(token) = config
        .session_token
        .as_deref()
        .filter(|token| !token.is_empty())
    {
        headers.push(("x-amz-security-token".to_string(), token.to_string()));
    }
    for (name, value) in extra {
        let name = name.to_ascii_lowercase();
        headers.retain(|(held, _)| held != &name);
        headers.push((name, value.clone()));
    }
    headers.sort_by(|left, right| left.0.cmp(&right.0));
    let canonical_headers = headers
        .iter()
        .map(|(name, value)| format!("{name}:{}\n", value.trim()))
        .collect::<String>();
    let signed_headers = headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request = format!(
        "{method}\n{uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload}"
    );
    let scope = format!("{date_stamp}/{}/s3/aws4_request", config.region.trim());
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical_request.as_bytes()))
    );
    let secret = format!("AWS4{}", config.secret_key);
    let date_key = hmac(secret.as_bytes(), &date_stamp);
    let region_key = hmac(&date_key, config.region.trim());
    let service_key = hmac(&region_key, "s3");
    let signing_key = hmac(&service_key, "aws4_request");
    let signature = hex(&hmac(&signing_key, &string_to_sign));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={signed_headers},Signature={signature}",
        config.access_key.trim()
    );
    headers.push(("authorization".to_string(), authorization));
    Ok(Signed { url, headers })
}

fn encode_segment(value: &str) -> String {
    utf8_percent_encode(value, ENCODE).to_string()
}

fn hmac(key: &[u8], data: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().into()
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_requests_use_public_endpoints_without_authorization() {
        let config = Config::default();
        assert!(!config.incomplete());
        let get = request(
            &config,
            "GET",
            "bucket",
            "a b/c",
            &[("list-type", "2".to_string())],
            &[("range", "bytes=0-1".to_string())],
        )
        .unwrap();
        assert!(
            get.url
                .starts_with("https://s3.amazonaws.com/bucket/a%20b/c?")
        );
        assert!(get.headers.iter().any(|(name, _)| name == "range"));
        assert!(get.headers.iter().all(|(name, _)| name != "authorization"));
        let oss = Config {
            endpoint: "https://oss-cn-hangzhou.aliyuncs.com".to_string(),
            region: "oss-cn-hangzhou".to_string(),
            ..Config::default()
        };
        assert!(oss.anonymous());
        let oss_get = request(&oss, "GET", "bucket", "k", &[], &[]).unwrap();
        assert_eq!(oss_get.url, "https://oss-cn-hangzhou.aliyuncs.com/bucket/k");
        let partial = Config {
            endpoint: "https://s3.example.com".to_string(),
            region: "us-east-1".to_string(),
            access_key: "key".to_string(),
            ..Config::default()
        };
        assert!(partial.incomplete());
        assert!(request(&partial, "GET", "bucket", "k", &[], &[]).is_err());
    }
}
