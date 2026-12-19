use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use semver::Version;
use sha2::{Digest, Sha256};
use thiserror::Error;
use ureq::ResponseExt;

mod notify;

pub use notify::notification;

const RELEASE_LATEST: &str = "https://github.com/formetaohy/Grana/releases/latest";
const RELEASE_DOWNLOAD: &str = "https://github.com/formetaohy/Grana/releases/download";
const ARCHIVE_LIMIT: u64 = 1 << 30;

#[derive(Debug, Error)]
pub enum Error {
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("request {url} failed: {message}")]
    Http { url: String, message: String },
    #[error("latest release URL carries no tag")]
    MissingTag,
    #[error("release tag {0:?} is not a semantic version")]
    InvalidTag(String),
    #[error("{os}/{arch} has no release archive")]
    UnsupportedPlatform {
        os: &'static str,
        arch: &'static str,
    },
    #[error("executable has no parent directory")]
    MissingExecutableDirectory,
    #[error("{archive} is missing from SHA256SUMS")]
    MissingChecksum { archive: String },
    #[error("{archive} checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch {
        archive: String,
        expected: String,
        actual: String,
    },
    #[error("archive has no file {0}")]
    MissingArchiveEntry(String),
    #[error("archive repeats file {0}")]
    DuplicateArchiveEntry(String),
    #[error("archive carries unexpected entry {0}")]
    UnexpectedArchiveEntry(String),
}

struct Release {
    tag: String,
    version: Version,
}

pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("package version must be semantic")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate { current: Version },
    Updated { from: Version, to: Version },
}

pub fn run() -> Result<Outcome, Error> {
    let current = current();
    let platform = platform()?;
    let install_dir = executable_directory()?;
    let files = installed_files();
    let agent = agent(Duration::from_secs(30), Duration::from_secs(300));
    let release = latest_release(&agent)?;
    if release.version <= current {
        return Ok(Outcome::UpToDate { current });
    }
    let archive_name = format!("grana-{}-{platform}.tar.gz", release.version);
    let base = format!("{RELEASE_DOWNLOAD}/{}", release.tag);
    let temporary = TempDirectory::create()?;
    let archive = temporary.path().join(&archive_name);
    download(&agent, &format!("{base}/{archive_name}"), &archive)?;
    let sums_path = temporary.path().join("SHA256SUMS");
    download(&agent, &format!("{base}/SHA256SUMS"), &sums_path)?;
    let sums = fs::read_to_string(&sums_path)?;
    verify_checksum(&sums, &archive_name, &archive)?;
    let staging = temporary.path().join("unpack");
    fs::create_dir(&staging)?;
    extract(&archive, &staging, &files)?;
    replace_installation(&install_dir, &staging, &files)?;
    Ok(Outcome::Updated {
        from: current,
        to: release.version,
    })
}

pub fn check() -> Result<Option<Version>, Error> {
    let current = current();
    let agent = agent(Duration::from_secs(30), Duration::from_secs(60));
    let release = latest_release(&agent)?;
    Ok((release.version > current).then_some(release.version))
}

fn agent(connect: Duration, read: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(connect))
        .timeout_recv_response(Some(read))
        .timeout_recv_body(Some(read))
        .user_agent(format!("grana/{}", env!("CARGO_PKG_VERSION")))
        .build();
    ureq::Agent::new_with_config(config)
}

fn platform() -> Result<&'static str, Error> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("windows-x64"),
        ("macos", "aarch64") => Ok("macos-arm64"),
        ("linux", "x86_64") => Ok("linux-x64"),
        _ => Err(Error::UnsupportedPlatform {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }),
    }
}

fn installed_files() -> Vec<String> {
    vec![format!("grana{}", std::env::consts::EXE_SUFFIX)]
}

fn executable_directory() -> Result<PathBuf, Error> {
    let executable = std::env::current_exe()?;
    executable
        .parent()
        .map(Path::to_path_buf)
        .ok_or(Error::MissingExecutableDirectory)
}

fn latest_release(agent: &ureq::Agent) -> Result<Release, Error> {
    let response = request(agent, RELEASE_LATEST)?;
    let url = response.get_uri().to_string();
    parse_release(&url)
}

pub(crate) fn fetch_latest_version(agent: &ureq::Agent) -> Result<Version, Error> {
    Ok(latest_release(agent)?.version)
}

fn parse_release(url: &str) -> Result<Release, Error> {
    let (_, tail) = url.rsplit_once("/tag/").ok_or(Error::MissingTag)?;
    let tag = tail.split('/').next().ok_or(Error::MissingTag)?;
    if tag.is_empty() {
        return Err(Error::MissingTag);
    }
    let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|_| Error::InvalidTag(tag.to_owned()))?;
    Ok(Release {
        tag: tag.to_owned(),
        version,
    })
}

fn request(agent: &ureq::Agent, url: &str) -> Result<ureq::http::Response<ureq::Body>, Error> {
    let response = agent.get(url).call().map_err(|error| Error::Http {
        url: url.to_owned(),
        message: error.to_string(),
    })?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(Error::Http {
            url: url.to_owned(),
            message: format!("status {status}"),
        });
    }
    Ok(response)
}

fn download(agent: &ureq::Agent, url: &str, destination: &Path) -> Result<(), Error> {
    let mut response = request(agent, url)?;
    let mut file = File::create(destination)?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(ARCHIVE_LIMIT + 1)
        .reader();
    let written = io::copy(&mut reader, &mut file)?;
    if written > ARCHIVE_LIMIT {
        return Err(Error::Http {
            url: url.to_owned(),
            message: "the download exceeds the size limit".to_string(),
        });
    }
    Ok(())
}

fn verify_checksum(sums: &str, archive: &str, path: &Path) -> Result<(), Error> {
    let expected = parse_checksum(sums, archive).ok_or_else(|| Error::MissingChecksum {
        archive: archive.to_owned(),
    })?;
    let actual = sha256_file(path)?;
    if expected != actual {
        return Err(Error::ChecksumMismatch {
            archive: archive.to_owned(),
            expected,
            actual,
        });
    }
    Ok(())
}

fn parse_checksum(sums: &str, archive: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let hash = fields.next()?.to_ascii_lowercase();
        let name = fields.next()?.trim_start_matches('*');
        (name == archive && is_sha256(&hash)).then_some(hash)
    })
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_file(path: &Path) -> Result<String, Error> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn extract(archive_path: &Path, destination: &Path, expected: &[String]) -> Result<(), Error> {
    let archive_file = File::open(archive_path)?;
    let mut archive = tar::Archive::new(GzDecoder::new(archive_file));
    let mut found = BTreeSet::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        let name = path
            .to_str()
            .ok_or_else(|| Error::UnexpectedArchiveEntry(path.display().to_string()))?
            .trim_start_matches("./")
            .to_owned();
        if entry.header().entry_type().is_dir() {
            let prefix = format!("{}/", name.trim_end_matches('/'));
            if expected
                .iter()
                .any(|candidate| candidate.starts_with(&prefix))
            {
                continue;
            }
            return Err(Error::UnexpectedArchiveEntry(name));
        }
        if !expected.iter().any(|candidate| candidate == &name)
            || !entry.header().entry_type().is_file()
        {
            return Err(Error::UnexpectedArchiveEntry(name));
        }
        if !found.insert(name.clone()) {
            return Err(Error::DuplicateArchiveEntry(name));
        }
        if !entry.unpack_in(destination)? {
            return Err(Error::UnexpectedArchiveEntry(name));
        }
    }
    for name in expected {
        if !found.contains(name) {
            return Err(Error::MissingArchiveEntry(name.clone()));
        }
    }
    Ok(())
}

fn staged_key(name: &str) -> String {
    name.replace(['/', '\\'], "__")
}

fn staged_path(install_dir: &Path, name: &str) -> PathBuf {
    install_dir.join(format!(".{}.new", staged_key(name)))
}

fn backup_path(install_dir: &Path, name: &str) -> PathBuf {
    install_dir.join(format!("{}.old", staged_key(name)))
}

fn replace_installation(install_dir: &Path, staging: &Path, files: &[String]) -> Result<(), Error> {
    for name in files {
        remove_if_present(&backup_path(install_dir, name))?;
        remove_if_present(&staged_path(install_dir, name))?;
    }
    for name in files {
        if let Err(error) = fs::copy(staging.join(name), staged_path(install_dir, name)) {
            cleanup_staged(install_dir, files);
            return Err(error.into());
        }
    }
    let mut replaced: Vec<(String, bool)> = Vec::new();
    for name in files {
        let target = install_dir.join(name);
        let backup = backup_path(install_dir, name);
        let temporary = staged_path(install_dir, name);
        let moved = target.exists();
        if moved && let Err(error) = fs::rename(&target, &backup) {
            rollback(install_dir, &replaced);
            cleanup_staged(install_dir, files);
            return Err(error.into());
        }
        if let Some(parent) = target.parent()
            && let Err(error) = fs::create_dir_all(parent)
        {
            if moved {
                let _ = fs::rename(&backup, &target);
            }
            rollback(install_dir, &replaced);
            cleanup_staged(install_dir, files);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temporary, &target) {
            if moved {
                let _ = fs::rename(&backup, &target);
            }
            rollback(install_dir, &replaced);
            cleanup_staged(install_dir, files);
            return Err(error.into());
        }
        replaced.push((name.clone(), moved));
    }
    for (name, moved) in replaced {
        if moved {
            let _ = fs::remove_file(backup_path(install_dir, &name));
        }
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<(), Error> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn rollback(install_dir: &Path, replaced: &[(String, bool)]) {
    for (name, moved) in replaced.iter().rev() {
        let target = install_dir.join(name);
        let _ = fs::remove_file(&target);
        if *moved {
            let _ = fs::rename(backup_path(install_dir, name), &target);
        }
    }
}

fn cleanup_staged(install_dir: &Path, files: &[String]) {
    for name in files {
        let _ = fs::remove_file(staged_path(install_dir, name));
    }
}

struct TempDirectory(PathBuf);

impl TempDirectory {
    fn create() -> Result<Self, Error> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("grana-update-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
