use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::thread::sleep;
use std::time::Duration;

use grana_sync::Cancel;
use ureq::Agent;

use crate::Error;

const ATTEMPTS: u32 = 4;
const BACKOFF: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const BODY_TIMEOUT: Duration = Duration::from_secs(120);
const BODY_LIMIT: u64 = 1 << 30;
const AGENT: &str = concat!("grana/", env!("CARGO_PKG_VERSION"));
const CHUNK: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    From(u64),
    Between(u64, u64),
}

impl Span {
    fn header(self) -> String {
        match self {
            Self::From(start) => format!("bytes={start}-"),
            Self::Between(start, end) => format!("bytes={start}-{end}"),
        }
    }

    fn start(self) -> u64 {
        match self {
            Self::From(start) | Self::Between(start, _) => start,
        }
    }

    fn length(self) -> Option<u64> {
        match self {
            Self::From(_) => None,
            Self::Between(start, end) => Some(end - start + 1),
        }
    }

    fn advance(self, bytes: u64) -> Self {
        match self {
            Self::From(start) => Self::From(start + bytes),
            Self::Between(start, end) => Self::Between((start + bytes).min(end), end),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presence {
    Missing,
    Object {
        size: Option<u64>,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    pub bytes: Vec<u8>,
    pub resumed: u64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Clone, Default)]
struct Validators {
    etag: Option<String>,
    last_modified: Option<String>,
}

impl Validators {
    fn header(&self) -> Option<String> {
        self.etag.clone().or_else(|| self.last_modified.clone())
    }

    fn matches(&self, other: &Validators) -> bool {
        match (&self.etag, &other.etag) {
            (Some(left), Some(right)) => left == right,
            _ => match (&self.last_modified, &other.last_modified) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            },
        }
    }
}

pub struct Client {
    agent: Agent,
}

enum Outcome<S, T> {
    Ready(T),
    Retry(Error, S),
    Refuse(Error),
}

enum Body {
    Complete,
    Truncated(Error),
    Refused(Error),
}

trait Store {
    fn held(&self) -> u64;

    fn expect(&mut self, total: u64);

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error>;

    fn reset(&mut self) -> Result<(), Error>;
}

impl Store for Vec<u8> {
    fn held(&self) -> u64 {
        self.len() as u64
    }

    fn expect(&mut self, _total: u64) {}

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.extend_from_slice(bytes);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), Error> {
        self.clear();
        Ok(())
    }
}

struct Sink<'a> {
    file: File,
    path: &'a Path,
    url: &'a str,
    written: u64,
    total: u64,
    cancel: &'a Cancel,
    progress: &'a mut dyn FnMut(u64, u64),
}

impl Sink<'_> {
    fn failed(&self, detail: String) -> Error {
        Error::Transport {
            url: self.url.to_string(),
            detail,
        }
    }
}

impl Store for Sink<'_> {
    fn held(&self) -> u64 {
        self.written
    }

    fn expect(&mut self, total: u64) {
        self.total = total;
    }

    fn absorb(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.cancel.cancelled() {
            return Err(Error::Stopped {
                url: self.url.to_string(),
            });
        }
        let held = format!("`{}`", self.path.display());
        self.file
            .write_all(bytes)
            .map_err(|error| self.failed(format!("{held}: {error}")))?;
        self.written += bytes.len() as u64;
        (self.progress)(self.written, self.total);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), Error> {
        let held = format!("`{}`", self.path.display());
        self.file
            .set_len(0)
            .and_then(|()| self.file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|error| self.failed(format!("{held}: {error}")))?;
        self.written = 0;
        Ok(())
    }
}

impl Client {
    pub fn new() -> Self {
        let config = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(RESPONSE_TIMEOUT))
            .timeout_recv_body(Some(BODY_TIMEOUT))
            .user_agent(AGENT)
            .build();
        Self {
            agent: Agent::new_with_config(config),
        }
    }

    pub fn shared() -> Arc<Self> {
        static SHARED: OnceLock<Arc<Client>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| Arc::new(Self::new())))
    }

    pub fn get(&self, url: &str, span: Option<Span>) -> Result<Option<Fetch>, Error> {
        let mut validators = Validators::default();
        let fetched = attempt(Vec::new(), |held| {
            self.drain(url, span, held, &mut validators, Some(BODY_LIMIT))
        })?;
        Ok(fetched.map(|(bytes, resumed)| Fetch {
            bytes,
            resumed,
            etag: validators.etag,
            last_modified: validators.last_modified,
        }))
    }

    pub fn probe(&self, url: &str) -> Result<Presence, Error> {
        attempt((), |()| self.head(url))
    }

    pub fn download(
        &self,
        url: &str,
        path: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, Error> {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .map_err(|error| Error::Transport {
                url: url.to_string(),
                detail: format!("`{}`: {error}", path.display()),
            })?;
        let sink = Sink {
            file,
            path,
            url,
            written: 0,
            total: 0,
            cancel,
            progress,
        };
        let mut validators = Validators::default();
        let Some((sink, _)) = attempt(sink, |sink| {
            self.drain(url, None, sink, &mut validators, None)
        })?
        else {
            return Err(Error::Status {
                url: url.to_string(),
                status: 404,
            });
        };
        Ok(sink.written)
    }

    fn drain<S: Store>(
        &self,
        url: &str,
        wanted: Option<Span>,
        mut store: S,
        validators: &mut Validators,
        limit: Option<u64>,
    ) -> Outcome<S, Option<(S, u64)>> {
        let base = store.held();
        if let Some(length) = wanted.and_then(Span::length)
            && base >= length
        {
            return Outcome::Ready(Some((store, base)));
        }
        let resume = wanted.is_none() && base > 0;
        let span = match wanted {
            Some(span) => Some(span.advance(base)),
            None if resume => Some(Span::From(base)),
            None => None,
        };
        let mut request = match span {
            Some(span) => self
                .agent
                .get(url)
                .header("Range", span.header())
                .header("Accept-Encoding", "identity"),
            None => self.agent.get(url),
        };
        if base > 0
            && let Some(if_range) = validators.header()
        {
            request = request.header("If-Range", if_range);
        }
        let mut response = match request.call() {
            Ok(response) => response,
            Err(error) => return classify(url, error, store),
        };
        let status = response.status().as_u16();
        if matches!(status, 404 | 410) {
            return Outcome::Ready(None);
        }
        if status == 412 && span.is_some() {
            return changed(url, wanted, store);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), store);
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let (span, base) = match (span, status) {
            (Some(_), 206) => (span, base),
            (Some(_), _) if wanted.is_some() => {
                return Outcome::Refuse(Error::Range {
                    url: url.to_string(),
                    detail: "the server answered the byte range with a whole response".to_string(),
                });
            }
            (Some(_), _) => match store.reset() {
                Ok(()) => (None, 0),
                Err(error) => return Outcome::Refuse(error),
            },
            (None, _) => (None, base),
        };
        let seen = Validators {
            etag: header(&response, "etag"),
            last_modified: header(&response, "last-modified"),
        };
        if base > 0 && seen.header().is_some() && !validators.matches(&seen) {
            return changed(url, wanted, store);
        }
        if seen.header().is_some() {
            *validators = seen;
        }
        let want = match span {
            Some(span) => match expected(url, &response, span) {
                Ok(length) => Some(length),
                Err(error) => return Outcome::Refuse(error),
            },
            None => header(&response, "content-length").and_then(|value| value.parse().ok()),
        };
        if let Some(want) = want {
            store.expect(base.saturating_add(want));
        }
        match read(&mut response, url, want, &mut store, limit) {
            Body::Complete => Outcome::Ready(Some((store, base))),
            Body::Truncated(error) => Outcome::Retry(error, store),
            Body::Refused(error) => Outcome::Refuse(error),
        }
    }

    fn head(&self, url: &str) -> Outcome<(), Presence> {
        let response = match self.agent.head(url).call() {
            Ok(response) => response,
            Err(error) => return classify(url, error, ()),
        };
        let status = response.status().as_u16();
        if matches!(status, 404 | 410) {
            return Outcome::Ready(Presence::Missing);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), ());
        }
        if matches!(status, 403 | 405 | 501) {
            return self.head_ranged(url);
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let size = header(&response, "content-length").and_then(|value| value.parse().ok());
        Outcome::Ready(presence(&response, size))
    }

    fn head_ranged(&self, url: &str) -> Outcome<(), Presence> {
        let response = match self
            .agent
            .get(url)
            .header("Range", Span::Between(0, 0).header())
            .header("Accept-Encoding", "identity")
            .call()
        {
            Ok(response) => response,
            Err(error) => return classify(url, error, ()),
        };
        let status = response.status().as_u16();
        if matches!(status, 404 | 410) {
            return Outcome::Ready(Presence::Missing);
        }
        if retryable(status) {
            return Outcome::Retry(status_error(url, status), ());
        }
        if !(200..300).contains(&status) {
            return Outcome::Refuse(status_error(url, status));
        }
        let size = match status {
            206 => range_of(&response).and_then(|range| range.total),
            _ => header(&response, "content-length").and_then(|value| value.parse().ok()),
        };
        Outcome::Ready(presence(&response, size))
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Presence {
    pub fn size(&self) -> Option<u64> {
        match self {
            Self::Missing => None,
            Self::Object { size, .. } => *size,
        }
    }
}

fn changed<S: Store>(
    url: &str,
    wanted: Option<Span>,
    mut store: S,
) -> Outcome<S, Option<(S, u64)>> {
    let error = Error::Range {
        url: url.to_string(),
        detail: "the source changed while a partial read was in flight".to_string(),
    };
    match wanted {
        Some(_) => Outcome::Refuse(error),
        None => match store.reset() {
            Ok(()) => Outcome::Retry(error, store),
            Err(reset) => Outcome::Refuse(reset),
        },
    }
}

fn attempt<S, T>(seed: S, mut call: impl FnMut(S) -> Outcome<S, T>) -> Result<T, Error> {
    let mut held = seed;
    for round in 0..ATTEMPTS {
        match call(held) {
            Outcome::Ready(value) => return Ok(value),
            Outcome::Refuse(error) => return Err(error),
            Outcome::Retry(error, retained) => {
                if round + 1 == ATTEMPTS {
                    return Err(error);
                }
                held = retained;
                sleep(BACKOFF * (1u32 << round));
            }
        }
    }
    unreachable!("the retry loop returns on its final round")
}

fn classify<S, T>(url: &str, error: ureq::Error, held: S) -> Outcome<S, T> {
    if matches!(error, ureq::Error::StatusCode(_)) {
        return Outcome::Refuse(Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        });
    }
    Outcome::Retry(
        Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        },
        held,
    )
}

fn status_error(url: &str, status: u16) -> Error {
    Error::Status {
        url: url.to_string(),
        status,
    }
}

fn presence(response: &ureq::http::Response<ureq::Body>, size: Option<u64>) -> Presence {
    Presence::Object {
        size,
        etag: header(response, "etag"),
        last_modified: header(response, "last-modified"),
    }
}

fn expected(
    url: &str,
    response: &ureq::http::Response<ureq::Body>,
    span: Span,
) -> Result<u64, Error> {
    let range = range_of(response).ok_or_else(|| Error::Range {
        url: url.to_string(),
        detail: "the partial response carries no usable content-range".to_string(),
    })?;
    if range.start != span.start() {
        return Err(Error::Range {
            url: url.to_string(),
            detail: format!(
                "the server answered the byte range {}-{} instead of one starting at {}",
                range.start,
                range.end,
                span.start()
            ),
        });
    }
    let awaited = span
        .length()
        .or_else(|| range.total.map(|total| total.saturating_sub(span.start())));
    let sent = range.end - range.start + 1;
    if let Some(awaited) = awaited
        && sent != awaited
    {
        return Err(Error::Range {
            url: url.to_string(),
            detail: format!("the server answered {sent} of the requested {awaited} bytes"),
        });
    }
    Ok(sent)
}

fn read<S: Store>(
    response: &mut ureq::http::Response<ureq::Body>,
    url: &str,
    want: Option<u64>,
    store: &mut S,
    limit: Option<u64>,
) -> Body {
    let already = store.held();
    let exceeds = limit.is_some_and(|limit| {
        already > limit
            || want.is_some_and(|want| already.checked_add(want).is_none_or(|end| end > limit))
    });
    if exceeds {
        return Body::Refused(Error::Size {
            url: url.to_string(),
        });
    }
    let guard = match (limit, want) {
        (_, Some(want)) => want.saturating_add(1),
        (Some(limit), None) => limit.saturating_sub(already).saturating_add(1),
        (None, None) => u64::MAX,
    };
    let mut reader = response.body_mut().with_config().limit(guard).reader();
    let mut buffer = [0u8; CHUNK];
    let mut gained: u64 = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                gained += count as u64;
                if want.is_some_and(|want| gained > want) {
                    return Body::Refused(Error::Range {
                        url: url.to_string(),
                        detail: "the server sent more bytes than its declared range".to_string(),
                    });
                }
                if let Err(error) = store.absorb(&buffer[..count]) {
                    return Body::Refused(error);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Body::Truncated(transport(url, error.into())),
        }
    }
    match want {
        Some(want) if gained != want => Body::Truncated(Error::Range {
            url: url.to_string(),
            detail: format!("the server sent {gained} of the {want} bytes still awaited"),
        }),
        _ if limit.is_some_and(|limit| store.held() > limit) => Body::Refused(Error::Size {
            url: url.to_string(),
        }),
        _ => Body::Complete,
    }
}

#[derive(Clone, Copy, Debug)]
struct Range {
    start: u64,
    end: u64,
    total: Option<u64>,
}

fn range_of(response: &ureq::http::Response<ureq::Body>) -> Option<Range> {
    let value = header(response, "content-range")?;
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let end = end.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = match total.trim() {
        "*" => None,
        total => Some(total.parse().ok()?),
    };
    Some(Range { start, end, total })
}

fn retryable(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500..=599)
}

fn transport(url: &str, error: ureq::Error) -> Error {
    match error {
        ureq::Error::BodyExceedsLimit(_) => Error::Size {
            url: url.to_string(),
        },
        error => Error::Transport {
            url: url.to_string(),
            detail: error.to_string(),
        },
    }
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}
