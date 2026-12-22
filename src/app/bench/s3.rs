use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, UNIX_EPOCH};

use grana_net::s3::Config;
use hmac::{Hmac, Mac};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest, Sha256};

use crate::app::bench::http::{decode_path, parse_range};

const REQUEST_LIMIT: usize = 64 * 1024;

const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Default)]
struct Stats {
    requests: AtomicU64,
    signatures: AtomicU64,
    signature_failures: AtomicU64,
    list_pages: AtomicU64,
    range_requests: AtomicU64,
    bytes_sent: AtomicU64,
}

struct State {
    root: PathBuf,
    bucket: String,
    prefix: String,
    page_size: usize,
    access_key: String,
    secret_key: String,
    region: String,
    stats: Stats,
}

struct Object {
    key: String,
    size: u64,
    etag: String,
}

pub struct LocalS3 {
    address: SocketAddr,
    state: Arc<State>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LocalS3 {
    pub fn serve(
        root: &Path,
        bucket: &str,
        prefix: &str,
        page_size: usize,
        config: &Config,
    ) -> Result<Self, String> {
        let root = std::fs::canonicalize(root).map_err(|error| {
            format!(
                "failed to open the served folder {}: {error}",
                root.display()
            )
        })?;
        if !root.is_dir() {
            return Err(format!(
                "the served path {} is not a folder",
                root.display()
            ));
        }
        if bucket.trim().is_empty() {
            return Err("the local s3 endpoint needs a bucket name".to_string());
        }
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("failed to bind the local s3 server: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("failed to configure the local s3 server: {error}"))?;
        let address = listener
            .local_addr()
            .map_err(|error| format!("failed to read the local s3 server address: {error}"))?;
        let state = Arc::new(State {
            root,
            bucket: bucket.to_string(),
            prefix: prefix.trim_matches('/').to_string(),
            page_size: page_size.max(1),
            access_key: config.access_key.trim().to_string(),
            secret_key: config.secret_key.trim().to_string(),
            region: config.region.trim().to_string(),
            stats: Stats::default(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let loop_state = Arc::clone(&state);
        let loop_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("grana.bench.s3".to_string())
            .spawn(move || {
                while !loop_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let state = Arc::clone(&loop_state);
                            let _ = std::thread::Builder::new()
                                .name("grana.bench.s3.connection".to_string())
                                .spawn(move || {
                                    let _ = handle_connection(stream, &state);
                                });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| format!("failed to start the local s3 server: {error}"))?;
        Ok(Self {
            address,
            state,
            stop,
            handle: Some(handle),
        })
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn requests(&self) -> u64 {
        self.state.stats.requests.load(Ordering::Relaxed)
    }

    pub fn signatures(&self) -> u64 {
        self.state.stats.signatures.load(Ordering::Relaxed)
    }

    pub fn signature_failures(&self) -> u64 {
        self.state.stats.signature_failures.load(Ordering::Relaxed)
    }

    pub fn list_pages(&self) -> u64 {
        self.state.stats.list_pages.load(Ordering::Relaxed)
    }

    pub fn range_requests(&self) -> u64 {
        self.state.stats.range_requests.load(Ordering::Relaxed)
    }
}

impl Drop for LocalS3 {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, state: &State) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if buffer.len() > REQUEST_LIMIT {
            return Ok(());
        }
    }
    let text = String::from_utf8_lossy(&buffer);
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Ok(());
    };
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let mut headers = BTreeMap::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    state.stats.requests.fetch_add(1, Ordering::Relaxed);
    let response = match verify(method, target, &headers, state) {
        Ok(()) => {
            state.stats.signatures.fetch_add(1, Ordering::Relaxed);
            route(method, target, &headers, state)
        }
        Err(detail) => {
            state
                .stats
                .signature_failures
                .fetch_add(1, Ordering::Relaxed);
            error(403, "SignatureDoesNotMatch", &detail)
        }
    };
    state
        .stats
        .bytes_sent
        .fetch_add(response.len() as u64, Ordering::Relaxed);
    stream.write_all(&response)?;
    stream.flush()
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(&mut text, "{byte:02x}");
    }
    text
}

fn hmac(key: &[u8], data: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("hmac accepts any key length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().into()
}

fn encode_segment(value: &str) -> String {
    utf8_percent_encode(value, ENCODE).to_string()
}

fn percent_decode(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err("the query carries a truncated percent escape".to_string());
            }
            let high = hex_digit(bytes[index + 1])?;
            let low = hex_digit(bytes[index + 2])?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).map_err(|_| "the query is not utf-8".to_string())
}

fn hex_digit(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err("the query carries an invalid percent escape".to_string()),
    }
}

fn query_pairs(target: &str) -> Result<Vec<(String, String)>, String> {
    let Some((_, query)) = target.split_once('?') else {
        return Ok(Vec::new());
    };
    let mut pairs = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        pairs.push((percent_decode(name)?, percent_decode(value)?));
    }
    Ok(pairs)
}

fn verify(
    method: &str,
    target: &str,
    headers: &BTreeMap<String, String>,
    state: &State,
) -> Result<(), String> {
    let authorization = headers
        .get("authorization")
        .ok_or_else(|| "the request carries no authorization header".to_string())?;
    let rest = authorization
        .strip_prefix("AWS4-HMAC-SHA256 ")
        .ok_or_else(|| "the authorization is not AWS4-HMAC-SHA256".to_string())?;
    let mut credential = None;
    let mut signed_headers = None;
    let mut signature = None;
    for part in rest.split(',') {
        let part = part.trim();
        let (name, value) = part
            .split_once('=')
            .ok_or_else(|| format!("the authorization part `{part}` is malformed"))?;
        match name {
            "Credential" => credential = Some(value),
            "SignedHeaders" => signed_headers = Some(value),
            "Signature" => signature = Some(value),
            _ => {}
        }
    }
    let credential =
        credential.ok_or_else(|| "the authorization names no credential".to_string())?;
    let signed_headers =
        signed_headers.ok_or_else(|| "the authorization lists no signed headers".to_string())?;
    let signature =
        signature.ok_or_else(|| "the authorization carries no signature".to_string())?;
    let scope = credential.split('/').collect::<Vec<_>>();
    if scope.len() != 5 {
        return Err("the credential scope is malformed".to_string());
    }
    if scope[0] != state.access_key
        || scope[2] != state.region
        || scope[3] != "s3"
        || scope[4] != "aws4_request"
    {
        return Err("the credential scope does not match the endpoint".to_string());
    }
    let date = scope[1];
    let amz_date = headers
        .get("x-amz-date")
        .ok_or_else(|| "the request carries no x-amz-date header".to_string())?;
    let payload = headers
        .get("x-amz-content-sha256")
        .ok_or_else(|| "the request carries no x-amz-content-sha256 header".to_string())?;
    let (uri, raw_query) = target.split_once('?').unwrap_or((target, ""));
    let pairs = query_pairs(target)?;
    let mut encoded = pairs
        .iter()
        .map(|(name, value)| (encode_segment(name), encode_segment(value)))
        .collect::<Vec<_>>();
    encoded.sort();
    let canonical_query = encoded
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let _ = raw_query;
    let names = signed_headers.split(';').collect::<Vec<_>>();
    let mut canonical_headers = String::new();
    for name in &names {
        let value = headers
            .get(*name)
            .ok_or_else(|| format!("the signed header `{name}` is missing"))?;
        canonical_headers.push_str(&format!("{name}:{}\n", value.trim()));
    }
    let canonical_request = format!(
        "{method}\n{uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload}"
    );
    let scope_text = format!("{date}/{}/s3/aws4_request", state.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope_text}\n{}",
        hex(&Sha256::digest(canonical_request.as_bytes()))
    );
    let secret = format!("AWS4{}", state.secret_key);
    let date_key = hmac(secret.as_bytes(), date);
    let region_key = hmac(&date_key, &state.region);
    let service_key = hmac(&region_key, "s3");
    let signing_key = hmac(&service_key, "aws4_request");
    let expected = hex(&hmac(&signing_key, &string_to_sign));
    if expected != signature {
        return Err("the request signature does not match".to_string());
    }
    Ok(())
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn error(status: u16, code: &str, message: &str) -> Vec<u8> {
    let reason = match status {
        403 => "Forbidden",
        404 => "Not Found",
        400 => "Bad Request",
        416 => "Range Not Satisfiable",
        _ => "Error",
    };
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{}</Code><Message>{}</Message></Error>",
        xml_escape(code),
        xml_escape(message)
    );
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn route(method: &str, target: &str, headers: &BTreeMap<String, String>, state: &State) -> Vec<u8> {
    let raw_path = target.split(['?', '#']).next().unwrap_or("/");
    let Some(decoded) = decode_path(raw_path) else {
        return error(400, "InvalidURI", "the path is not valid");
    };
    let trimmed = decoded.trim_start_matches('/');
    let (bucket, key) = trimmed.split_once('/').unwrap_or((trimmed, ""));
    if bucket != state.bucket {
        return error(404, "NoSuchBucket", "the bucket does not exist");
    }
    let pairs = match query_pairs(target) {
        Ok(pairs) => pairs,
        Err(detail) => return error(400, "InvalidArgument", &detail),
    };
    let query = pairs.iter().cloned().collect::<BTreeMap<String, String>>();
    if method == "GET" && key.is_empty() {
        return list(&query, state);
    }
    if method != "GET" && method != "HEAD" {
        return error(405, "MethodNotAllowed", "the method is not supported");
    }
    object(method, key, headers, state)
}

fn objects(state: &State) -> Result<Vec<Object>, String> {
    fn walk(
        base: &Path,
        folder: &Path,
        out: &mut Vec<(String, PathBuf, u64)>,
    ) -> Result<(), String> {
        let entries = std::fs::read_dir(folder)
            .map_err(|error| format!("failed to read {}: {error}", folder.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = entry.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                walk(base, &path, out)?;
            } else if metadata.is_file() {
                let relative = path
                    .strip_prefix(base)
                    .map_err(|error| error.to_string())?
                    .components()
                    .map(|component| component.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((relative, path, metadata.len()));
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(&state.root, &state.root, &mut found)?;
    found.sort_by(|left, right| left.0.cmp(&right.0));
    let mut out = Vec::with_capacity(found.len());
    for (relative, path, size) in found {
        let key = if state.prefix.is_empty() {
            relative
        } else {
            format!("{}/{}", state.prefix, relative)
        };
        let modified = std::fs::metadata(&path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos());
        let etag = format!("\"{size:x}-{modified:x}\"");
        out.push(Object { key, size, etag });
    }
    Ok(out)
}

enum Listed {
    Object(Object),
    Prefix(String),
}

impl Listed {
    fn key(&self) -> &str {
        match self {
            Self::Object(object) => &object.key,
            Self::Prefix(prefix) => prefix,
        }
    }
}

fn list(query: &BTreeMap<String, String>, state: &State) -> Vec<u8> {
    let prefix = query.get("prefix").cloned().unwrap_or_default();
    let delimiter = query
        .get("delimiter")
        .cloned()
        .filter(|value| !value.is_empty());
    let token = query.get("continuation-token").cloned();
    let offset = match token.as_deref().map(str::parse::<usize>) {
        Some(Ok(offset)) => offset,
        Some(Err(_)) => return error(400, "InvalidArgument", "the continuation token is invalid"),
        None => 0usize,
    };
    let Ok(all) = objects(state) else {
        return error(500, "InternalError", "the served folder cannot be read");
    };
    let mut entries = Vec::new();
    let mut prefixes = std::collections::BTreeSet::new();
    for object in all {
        if !object.key.starts_with(&prefix) {
            continue;
        }
        match delimiter.as_deref() {
            Some(delimiter) => {
                let remainder = &object.key[prefix.len()..];
                if let Some(position) = remainder.find(delimiter) {
                    prefixes.insert(format!("{prefix}{}", &remainder[..=position]));
                } else {
                    entries.push(Listed::Object(object));
                }
            }
            None => entries.push(Listed::Object(object)),
        }
    }
    for prefix in prefixes {
        entries.push(Listed::Prefix(prefix));
    }
    entries.sort_by(|left, right| left.key().cmp(right.key()));
    let end = offset.saturating_add(state.page_size).min(entries.len());
    let truncated = end < entries.len();
    let slice = entries.get(offset..end).unwrap_or(&[]);
    state.stats.list_pages.fetch_add(1, Ordering::Relaxed);
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    xml.push_str("<ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
    xml.push_str(&format!("<Name>{}</Name>", xml_escape(&state.bucket)));
    xml.push_str(&format!("<Prefix>{}</Prefix>", xml_escape(&prefix)));
    xml.push_str(&format!("<KeyCount>{}</KeyCount>", slice.len()));
    xml.push_str(&format!("<MaxKeys>{}</MaxKeys>", state.page_size));
    xml.push_str(&format!(
        "<IsTruncated>{}</IsTruncated>",
        if truncated { "true" } else { "false" }
    ));
    if truncated {
        xml.push_str(&format!(
            "<NextContinuationToken>{end}</NextContinuationToken>"
        ));
    }
    for entry in slice {
        match entry {
            Listed::Object(object) => {
                xml.push_str(&format!(
                    "<Contents><Key>{}</Key><Size>{}</Size><ETag>{}</ETag></Contents>",
                    xml_escape(&object.key),
                    object.size,
                    xml_escape(&object.etag)
                ));
            }
            Listed::Prefix(prefix) => {
                xml.push_str(&format!(
                    "<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>",
                    xml_escape(prefix)
                ));
            }
        }
    }
    xml.push_str("</ListBucketResult>");
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
        xml.len()
    )
    .into_bytes()
}

fn object(method: &str, key: &str, headers: &BTreeMap<String, String>, state: &State) -> Vec<u8> {
    let relative = if state.prefix.is_empty() {
        key.to_string()
    } else {
        let prefix = format!("{}/", state.prefix);
        let Some(relative) = key.strip_prefix(&prefix) else {
            return error(
                404,
                "NoSuchKey",
                "the object is not under the served prefix",
            );
        };
        relative.to_string()
    };
    let mut path = state.root.clone();
    for component in relative.split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return error(400, "InvalidURI", "the object key climbs out of the root");
        }
        path.push(component);
    }
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return error(404, "NoSuchKey", "the object does not exist"),
    };
    let size = metadata.len();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let etag = format!("\"{size:x}-{modified:x}\"");
    if headers
        .get("if-none-match")
        .is_some_and(|value| value == &etag || value == "*")
    {
        return format!(
            "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
    }
    let range = headers.get("range").map(String::as_str);
    if range.is_some() {
        state.stats.range_requests.fetch_add(1, Ordering::Relaxed);
    }
    let span = match range {
        Some(value) => match parse_range(value, size) {
            Some(Ok(span)) => Some(span),
            _ => {
                return format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .into_bytes();
            }
        },
        None => None,
    };
    let (start, end) = span.unwrap_or((0, size.saturating_sub(1)));
    let length = if size == 0 {
        0
    } else {
        (end - start + 1) as usize
    };
    let head = if span.is_some() {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {length}\r\nContent-Range: bytes {start}-{end}/{size}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nAccept-Ranges: bytes\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
        )
    };
    let mut out = head.into_bytes();
    if method == "GET" && size > 0 {
        match std::fs::read(&path) {
            Ok(bytes) => out.extend_from_slice(&bytes[start as usize..=end as usize]),
            Err(_) => return error(500, "InternalError", "the object cannot be read"),
        }
    }
    out
}
