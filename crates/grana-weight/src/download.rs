use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;

use xxhash_rust::xxh3::Xxh3;

use crate::Error;
use crate::model::Asset;

const BUFFER: usize = 1 << 20;
const WORKERS: usize = 32;
const CHUNK: u64 = 2 << 20;
const ATTEMPTS: usize = 4;

pub(crate) fn fetch(
    asset: &Asset,
    target: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Error> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| Error::storage(format!("`{}`: {error}", parent.display())))?;
    }
    let atomic = grana_file::Atomic::file(target)
        .map_err(|error| Error::storage(format!("`{}`: {error}", target.display())))?;
    let staging = atomic.staging().to_path_buf();
    progress(0, asset.length);
    let digest = match segmented(asset, &staging, cancel, progress)? {
        Some(digest) => digest,
        None => stream(asset, &staging, cancel, progress)?,
    };
    atomic
        .commit()
        .map_err(|error| Error::storage(format!("`{}`: {error}", target.display())))?;
    if let Err(error) = crate::integrity::record_digest(target, &digest) {
        let _ = fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(120)))
        .build()
        .new_agent()
}

fn segmented(
    asset: &Asset,
    staging: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Option<String>, Error> {
    let probe = match agent().get(asset.url).header("Range", "bytes=0-0").call() {
        Ok(response) => response,
        Err(_) => return Ok(None),
    };
    if probe.status() != 206 {
        return Ok(None);
    }
    drop(probe);
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(staging)
        .map_err(|error| Error::storage(format!("`{}`: {error}", staging.display())))?;
    file.set_len(asset.length)
        .map_err(|error| Error::storage(format!("`{}`: {error}", staging.display())))?;
    let next = Arc::new(AtomicU64::new(0));
    let aborted = Arc::new(AtomicBool::new(false));
    let written = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::with_capacity(WORKERS);
    for _ in 0..WORKERS {
        let next = Arc::clone(&next);
        let aborted = Arc::clone(&aborted);
        let written = Arc::clone(&written);
        let url = asset.url;
        let total = asset.length;
        let path = staging.to_path_buf();
        handles.push(std::thread::spawn(move || -> Result<(), Error> {
            let agent = agent();
            let file = match OpenOptions::new().write(true).open(&path) {
                Ok(file) => file,
                Err(error) => {
                    aborted.store(true, Ordering::SeqCst);
                    return Err(Error::storage(format!("`{}`: {error}", path.display())));
                }
            };
            loop {
                if aborted.load(Ordering::SeqCst) {
                    break;
                }
                let start = next.fetch_add(CHUNK, Ordering::SeqCst);
                if start >= total {
                    break;
                }
                let end = (start + CHUNK).min(total) - 1;
                let mut data = None;
                for attempt in 0..ATTEMPTS {
                    match agent
                        .get(url)
                        .header("Range", &format!("bytes={start}-{end}"))
                        .call()
                    {
                        Ok(response) => {
                            let want = end - start + 1;
                            let range = response
                                .headers()
                                .get("content-range")
                                .and_then(|value| value.to_str().ok());
                            let declared = response
                                .headers()
                                .get("content-length")
                                .and_then(|value| value.to_str().ok())
                                .and_then(|value| value.parse::<u64>().ok());
                            let declared_matches =
                                response.headers().get("content-length").is_none()
                                    || declared == Some(want);
                            if response.status() == 206
                                && range_matches(range, start, end, total)
                                && declared_matches
                            {
                                let mut body =
                                    Vec::with_capacity(usize::try_from(want).unwrap_or(0));
                                let reader = response.into_body().into_reader();
                                if reader
                                    .take(want.saturating_add(1))
                                    .read_to_end(&mut body)
                                    .is_ok()
                                    && body.len() as u64 == want
                                {
                                    data = Some(body);
                                    break;
                                }
                            }
                            std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
                        }
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(500 * (attempt as u64 + 1)));
                        }
                    }
                }
                let Some(data) = data else {
                    aborted.store(true, Ordering::SeqCst);
                    return Err(Error::download(format!(
                        "the byte range {start}-{end} never arrived"
                    )));
                };
                if let Err(error) = write_at(&file, &data, start) {
                    aborted.store(true, Ordering::SeqCst);
                    return Err(Error::storage(format!("`{}`: {error}", path.display())));
                }
                written.fetch_add(data.len() as u64, Ordering::SeqCst);
            }
            Ok(())
        }));
    }
    loop {
        if handles.iter().all(|handle| handle.is_finished()) {
            break;
        }
        progress(
            written.load(Ordering::SeqCst).min(asset.length),
            asset.length,
        );
        if cancel.load(Ordering::Relaxed) {
            aborted.store(true, Ordering::SeqCst);
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    let mut failure = None;
    let mut panicked = None;
    for handle in handles {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if failure.is_none() {
                    failure = Some(error);
                }
            }
            Err(payload) => {
                if panicked.is_none() {
                    panicked = Some(payload);
                }
            }
        }
    }
    if let Some(payload) = panicked {
        std::panic::resume_unwind(payload);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if let Some(error) = failure {
        return Err(error);
    }
    let written = written.load(Ordering::SeqCst);
    if written == asset.length {
        progress(written, asset.length);
    }
    if written != asset.length {
        return Err(Error::download("the segmented download is incomplete"));
    }
    Ok(Some(verify(asset, staging)?))
}

fn stream(
    asset: &Asset,
    staging: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<String, Error> {
    let response = agent()
        .get(asset.url)
        .call()
        .map_err(|error| Error::download(error.to_string()))?;
    let total = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .unwrap_or(asset.length);
    let mut reader = response.into_body().into_reader();
    let mut writer = BufWriter::new(
        File::create(staging)
            .map_err(|error| Error::storage(format!("`{}`: {error}", staging.display())))?,
    );
    let mut hasher = Xxh3::new();
    let mut buffer = vec![0u8; BUFFER];
    let mut written = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            return Err(Error::Cancelled);
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|error| Error::download(error.to_string()))?;
        if read == 0 {
            break;
        }
        writer
            .write_all(&buffer[..read])
            .map_err(|error| Error::storage(format!("`{}`: {error}", staging.display())))?;
        hasher.update(&buffer[..read]);
        written += read as u64;
        if written > asset.length {
            return Err(Error::download("the download exceeds the declared length"));
        }
        progress(written.min(total), total);
    }
    writer
        .flush()
        .map_err(|error| Error::storage(format!("`{}`: {error}", staging.display())))?;
    drop(writer);
    if written != asset.length {
        return Err(Error::download("the download is incomplete"));
    }
    let digest = format!("{:032x}", hasher.digest128());
    if digest != asset.checksum {
        let _ = fs::remove_file(staging);
        return Err(Error::Checksum);
    }
    Ok(digest)
}

fn range_matches(range: Option<&str>, start: u64, end: u64, total: u64) -> bool {
    let Some(range) = range else {
        return false;
    };
    let Some(received) = range.strip_prefix(&format!("bytes {start}-{end}/")) else {
        return false;
    };
    received == "*" || received.parse::<u64>().is_ok_and(|value| value == total)
}

#[cfg(windows)]
fn write_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    let mut written = 0;
    while written < data.len() {
        let count = file.seek_write(&data[written..], offset + written as u64)?;
        if count == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
        }
        written += count;
    }
    Ok(())
}

#[cfg(unix)]
fn write_at(file: &File, data: &[u8], offset: u64) -> std::io::Result<()> {
    file.write_all_at(data, offset)
}

fn verify(asset: &Asset, path: &Path) -> Result<String, Error> {
    let mut file = File::open(path)
        .map_err(|error| Error::storage(format!("`{}`: {error}", path.display())))?;
    let mut hasher = Xxh3::new();
    let mut buffer = vec![0u8; BUFFER];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| Error::storage(format!("`{}`: {error}", path.display())))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = format!("{:032x}", hasher.digest128());
    if digest != asset.checksum {
        let _ = fs::remove_file(path);
        return Err(Error::Checksum);
    }
    Ok(digest)
}
