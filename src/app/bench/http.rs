use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, UNIX_EPOCH};

const REQUEST_LIMIT: usize = 64 * 1024;

#[derive(Default)]
struct Stats {
    requests: AtomicU64,
    conditional_hits: AtomicU64,
    range_requests: AtomicU64,
    bytes_sent: AtomicU64,
}

pub struct LocalServer {
    address: SocketAddr,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LocalServer {
    pub fn serve(root: &Path) -> Result<Self, String> {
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
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|error| format!("failed to bind the local benchmark server: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("failed to configure the local benchmark server: {error}"))?;
        let address = listener.local_addr().map_err(|error| {
            format!("failed to read the local benchmark server address: {error}")
        })?;
        let stats = Arc::new(Stats::default());
        let stop = Arc::new(AtomicBool::new(false));
        let loop_stats = Arc::clone(&stats);
        let loop_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("grana.bench.http".to_string())
            .spawn(move || {
                while !loop_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let root = root.clone();
                            let stats = Arc::clone(&loop_stats);
                            let _ = std::thread::Builder::new()
                                .name("grana.bench.http.connection".to_string())
                                .spawn(move || {
                                    let _ = handle_connection(stream, &root, &stats);
                                });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| format!("failed to start the local benchmark server: {error}"))?;
        Ok(Self {
            address,
            stats,
            stop,
            handle: Some(handle),
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn requests(&self) -> u64 {
        self.stats.requests.load(Ordering::Relaxed)
    }

    pub fn conditional_hits(&self) -> u64 {
        self.stats.conditional_hits.load(Ordering::Relaxed)
    }

    pub fn range_requests(&self) -> u64 {
        self.stats.range_requests.load(Ordering::Relaxed)
    }

    pub fn bytes_sent(&self) -> u64 {
        self.stats.bytes_sent.load(Ordering::Relaxed)
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, root: &Path, stats: &Stats) -> std::io::Result<()> {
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
    let mut range = None;
    let mut if_none_match = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "range" => range = Some(value.trim().to_string()),
            "if-none-match" => if_none_match = Some(value.trim().to_string()),
            _ => {}
        }
    }
    stats.requests.fetch_add(1, Ordering::Relaxed);
    let response = respond(
        method,
        target,
        range.as_deref(),
        if_none_match.as_deref(),
        root,
        stats,
    );
    stats
        .bytes_sent
        .fetch_add(response.len() as u64, Ordering::Relaxed);
    stream.write_all(&response)?;
    stream.flush()
}

fn respond(
    method: &str,
    target: &str,
    range: Option<&str>,
    if_none_match: Option<&str>,
    root: &Path,
    stats: &Stats,
) -> Vec<u8> {
    if method != "GET" && method != "HEAD" {
        return simple(405, "Method Not Allowed");
    }
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let Some(relative) = decode_path(path) else {
        return simple(400, "Bad Request");
    };
    let mut file = root.to_path_buf();
    for component in relative.trim_start_matches('/').split('/') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            return simple(400, "Bad Request");
        }
        file.push(component);
    }
    let metadata = match std::fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return simple(404, "Not Found"),
    };
    let size = metadata.len();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos());
    let etag = format!("\"{size:x}-{modified:x}\"");
    if if_none_match.is_some_and(|value| value == etag || value == "*") {
        stats.conditional_hits.fetch_add(1, Ordering::Relaxed);
        return format!(
            "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
    }
    if range.is_some() {
        stats.range_requests.fetch_add(1, Ordering::Relaxed);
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
    let bytes = if method == "GET" {
        match std::fs::read(&file) {
            Ok(bytes) => bytes,
            Err(_) => return simple(500, "Internal Server Error"),
        }
    } else {
        Vec::new()
    };
    let (start, end) = span.unwrap_or((0, size.saturating_sub(1)));
    let length = if size == 0 {
        0
    } else {
        (end - start + 1) as usize
    };
    let slice = if method == "GET" && size > 0 {
        &bytes[start as usize..=end as usize]
    } else {
        &[][..]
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
    if method == "GET" {
        out.extend_from_slice(slice);
    }
    out
}

fn simple(status: u16, reason: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .into_bytes()
}

pub(crate) fn parse_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let rest = value.trim().strip_prefix("bytes=")?;
    if rest.contains(',') {
        return Some(Err(()));
    }
    let (start, end) = rest.split_once('-')?;
    if size == 0 {
        return Some(Err(()));
    }
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?;
        if suffix == 0 {
            return Some(Err(()));
        }
        return Some(Ok((size.saturating_sub(suffix), size - 1)));
    }
    let start = start.parse::<u64>().ok()?;
    if start >= size {
        return Some(Err(()));
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

pub(crate) fn decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex(bytes[index + 1])?;
            let low = hex(bytes[index + 2])?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
