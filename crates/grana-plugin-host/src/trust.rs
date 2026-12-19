use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use grana_plugin_api::{Digest, Manifest};
use serde::{Deserialize, Serialize};

use crate::registry::PluginError;

pub(crate) const SIGNATURE_FILE: &str = "plugin.sig.toml";

const TRUST_FILE: &str = "trust.toml";

const FORMAT: u32 = 1;

const ALGORITHM: &str = "ed25519";

const DEFAULT_CHANNEL: &str = "stable";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustFile {
    format: u32,
    #[serde(default)]
    require_signature: bool,
    #[serde(default, rename = "key")]
    keys: Vec<TrustedKey>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedKey {
    name: String,
    public_key: String,
    #[serde(default = "default_channels")]
    channels: Vec<String>,
}

impl TrustedKey {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    pub fn channels(&self) -> &[String] {
        &self.channels
    }
}

fn default_channels() -> Vec<String> {
    vec![DEFAULT_CHANNEL.to_string()]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrustPolicy {
    require_signature: bool,
    keys: usize,
}

impl TrustPolicy {
    pub fn require_signature(self) -> bool {
        self.require_signature
    }

    pub fn keys(self) -> usize {
        self.keys
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    format: u32,
    private_key: String,
    public_key: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignatureFile {
    format: u32,
    algorithm: String,
    channel: String,
    public_key: String,
    signature: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexSignatureFile {
    format: u32,
    algorithm: String,
    channel: String,
    revision: u64,
    digest: Digest,
    public_key: String,
    signature: String,
}

pub(crate) enum Trust {
    Verified { key: String, channel: String },
    Unsigned,
}

impl Trust {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Verified { key, channel } => format!("verified:{key}:{channel}"),
            Self::Unsigned => "unsigned".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureStatus {
    Verified { key: String, channel: String },
    Unsigned,
    Invalid { detail: String, hint: &'static str },
}

impl SignatureStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Verified { key, channel } => format!("verified:{key}:{channel}"),
            Self::Unsigned => "unsigned".to_string(),
            Self::Invalid { .. } => "invalid".to_string(),
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::Verified { .. } => "verified",
            Self::Unsigned => "unsigned",
            Self::Invalid { .. } => "invalid",
        }
    }

    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Verified { key, .. } => Some(key),
            Self::Unsigned | Self::Invalid { .. } => None,
        }
    }

    pub fn channel(&self) -> Option<&str> {
        match self {
            Self::Verified { channel, .. } => Some(channel),
            Self::Unsigned | Self::Invalid { .. } => None,
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Invalid { detail, .. } => Some(detail),
            Self::Verified { .. } | Self::Unsigned => None,
        }
    }

    pub fn hint(&self) -> Option<&'static str> {
        match self {
            Self::Verified { .. } => None,
            Self::Unsigned => Some(
                "sign the package with `grana plugin sign <source> --key <key>` and trust its key with `grana plugin trust add <name> <public-key>`",
            ),
            Self::Invalid { hint, .. } => Some(hint),
        }
    }
}

pub(crate) fn signature_path(manifest: &Path) -> PathBuf {
    manifest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(SIGNATURE_FILE)
}

pub(crate) fn inspect(
    root: Option<&Path>,
    manifest_path: &Path,
    manifest: &Manifest,
    digest: Digest,
) -> SignatureStatus {
    match verify_at(root, manifest_path, manifest, digest, None, false) {
        Ok(Trust::Verified { key, channel }) => SignatureStatus::Verified { key, channel },
        Ok(Trust::Unsigned) => SignatureStatus::Unsigned,
        Err(error) => SignatureStatus::Invalid {
            detail: error.to_string(),
            hint: error.hint(),
        },
    }
}

pub(crate) fn valid_channel(channel: &str) -> bool {
    !channel.is_empty()
        && channel.len() <= 64
        && channel.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name == name.trim()
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn parse_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 {
        return None;
    }
    let mut bytes = [0u8; N];
    for (slot, pair) in text.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let digits = std::str::from_utf8(pair).ok()?;
        bytes[slot] = u8::from_str_radix(digits, 16).ok()?;
    }
    Some(bytes)
}

fn normalize_key(text: &str) -> Option<String> {
    parse_hex::<32>(text.trim()).map(|bytes| hex(&bytes))
}

fn payload(manifest: &Manifest, digest: Digest, channel: &str) -> String {
    format!(
        "grana-plugin-v1\n{}\n{}\n{}\n{}",
        manifest.name,
        manifest.version,
        digest.hex(),
        channel
    )
}

fn index_payload(revision: u64, digest: Digest, channel: &str) -> String {
    format!(
        "grana-plugin-index-v1\n{channel}\n{revision}\n{}",
        digest.hex()
    )
}

fn load_key(key_path: &Path) -> Result<SigningKey, PluginError> {
    let text =
        fs::read_to_string(key_path).map_err(|error| PluginError::io("read", key_path, error))?;
    let key = toml::from_str::<KeyFile>(&text).map_err(|error| PluginError::Key {
        name: key_path.display().to_string(),
        detail: format!("the key file is not valid toml: {error}"),
    })?;
    if key.format != FORMAT {
        return Err(PluginError::Key {
            name: key_path.display().to_string(),
            detail: format!("format {} is not supported", key.format),
        });
    }
    let secret = parse_hex::<32>(&key.private_key).ok_or_else(|| PluginError::Key {
        name: key_path.display().to_string(),
        detail: "the private key holds 64 hexadecimal digits".to_string(),
    })?;
    let signing = SigningKey::from_bytes(&secret);
    let public = signing.verifying_key().to_bytes();
    if normalize_key(&key.public_key).as_deref() != Some(hex(&public).as_str()) {
        return Err(PluginError::Key {
            name: key_path.display().to_string(),
            detail: "the public key does not match the private key".to_string(),
        });
    }
    Ok(signing)
}

fn read_trust(root: &Path) -> Result<TrustFile, PluginError> {
    read_trust_opt(Some(root))
}

fn read_trust_opt(root: Option<&Path>) -> Result<TrustFile, PluginError> {
    let Some(root) = root else {
        return Ok(TrustFile {
            format: FORMAT,
            require_signature: false,
            keys: Vec::new(),
        });
    };
    let path = root.join(TRUST_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TrustFile {
                format: FORMAT,
                require_signature: false,
                keys: Vec::new(),
            });
        }
        Err(error) => return Err(PluginError::io("read", &path, error)),
    };
    let file = toml::from_str::<TrustFile>(&text).map_err(|error| PluginError::Trust {
        path: path.display().to_string(),
        detail: error.to_string(),
    })?;
    if file.format != FORMAT {
        return Err(PluginError::Trust {
            path: path.display().to_string(),
            detail: format!("format {} is not supported", file.format),
        });
    }
    for key in &file.keys {
        if !valid_name(&key.name) {
            return Err(PluginError::Trust {
                path: path.display().to_string(),
                detail: format!("the key name {} is not a plain name", key.name),
            });
        }
        if normalize_key(&key.public_key).is_none() {
            return Err(PluginError::Trust {
                path: path.display().to_string(),
                detail: format!("the key {} does not hold 64 hexadecimal digits", key.name),
            });
        }
        if key.channels.is_empty() || key.channels.iter().any(|channel| !valid_channel(channel)) {
            return Err(PluginError::Trust {
                path: path.display().to_string(),
                detail: format!("the key {} lists invalid channels", key.name),
            });
        }
    }
    Ok(file)
}

fn write_trust(root: &Path, file: &TrustFile) -> Result<(), PluginError> {
    fs::create_dir_all(root).map_err(|error| PluginError::io("create", root, error))?;
    let text = toml::to_string_pretty(file).map_err(|error| PluginError::Trust {
        path: root.join(TRUST_FILE).display().to_string(),
        detail: error.to_string(),
    })?;
    let path = root.join(TRUST_FILE);
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))
}

pub(crate) fn list(root: &Path) -> Result<Vec<TrustedKey>, PluginError> {
    Ok(read_trust(root)?.keys)
}

pub(crate) fn policy(root: &Path) -> Result<TrustPolicy, PluginError> {
    let file = read_trust(root)?;
    Ok(TrustPolicy {
        require_signature: file.require_signature,
        keys: file.keys.len(),
    })
}

pub(crate) fn add(
    root: &Path,
    name: &str,
    public_key: &str,
    channels: &[String],
) -> Result<TrustedKey, PluginError> {
    if !valid_name(name) {
        return Err(PluginError::Key {
            name: name.to_string(),
            detail: "the key name is a plain name of at most 64 characters".to_string(),
        });
    }
    let public_key = normalize_key(public_key).ok_or_else(|| PluginError::Key {
        name: name.to_string(),
        detail: "the public key holds 64 hexadecimal digits".to_string(),
    })?;
    let channels = match channels {
        [] => vec![DEFAULT_CHANNEL.to_string()],
        channels => channels.to_vec(),
    };
    if channels.iter().any(|channel| !valid_channel(channel)) {
        return Err(PluginError::Key {
            name: name.to_string(),
            detail: "every channel is a plain name of at most 64 characters".to_string(),
        });
    }
    let mut file = read_trust(root)?;
    if file
        .keys
        .iter()
        .any(|key| key.name != name && key.public_key.eq_ignore_ascii_case(&public_key))
    {
        return Err(PluginError::Key {
            name: name.to_string(),
            detail: "another trusted key already holds this public key".to_string(),
        });
    }
    let key = TrustedKey {
        name: name.to_string(),
        public_key,
        channels,
    };
    match file.keys.iter_mut().find(|held| held.name == name) {
        Some(held) => *held = key.clone(),
        None => file.keys.push(key.clone()),
    }
    write_trust(root, &file)?;
    Ok(key)
}

pub(crate) fn remove(root: &Path, name: &str) -> Result<(), PluginError> {
    let mut file = read_trust(root)?;
    let before = file.keys.len();
    file.keys.retain(|key| key.name != name);
    if file.keys.len() == before {
        return Err(PluginError::UntrustedName {
            name: name.to_string(),
        });
    }
    write_trust(root, &file)
}

pub fn generate_key(path: &Path) -> Result<String, PluginError> {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).map_err(|error| PluginError::Key {
        name: path.display().to_string(),
        detail: format!("failed to gather randomness: {error}"),
    })?;
    let signing = SigningKey::from_bytes(&secret);
    let public = signing.verifying_key().to_bytes();
    let file = KeyFile {
        format: FORMAT,
        private_key: hex(&secret),
        public_key: hex(&public),
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| PluginError::io("create", parent, error))?;
    }
    let text = toml::to_string_pretty(&file).map_err(|error| PluginError::Key {
        name: path.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(path, text.as_bytes())
        .map_err(|error| PluginError::io("write", path, error))?;
    Ok(hex(&public))
}

pub fn sign_package(source: &Path, key_path: &Path, channel: &str) -> Result<PathBuf, PluginError> {
    if !valid_channel(channel) {
        return Err(PluginError::Key {
            name: key_path.display().to_string(),
            detail: "the channel is a plain name of at most 64 characters".to_string(),
        });
    }
    let manifest_path = crate::registry::resolve_source(source)?;
    let manifest = Manifest::read(&manifest_path)?;
    let bytes = manifest.load(&manifest_path)?;
    let digest = Digest::of(&bytes);
    let signing = load_key(key_path)?;
    let public = signing.verifying_key().to_bytes();
    let signature = signing.sign(payload(&manifest, digest, channel).as_bytes());
    let file = SignatureFile {
        format: FORMAT,
        algorithm: ALGORITHM.to_string(),
        channel: channel.to_string(),
        public_key: hex(&public),
        signature: hex(&signature.to_bytes()),
    };
    let path = signature_path(&manifest_path);
    let text = toml::to_string_pretty(&file).map_err(|error| PluginError::Signature {
        name: manifest.name.clone(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))?;
    Ok(path)
}

pub(crate) fn sign_index(
    source: &Path,
    bytes: &[u8],
    revision: u64,
    key_path: &Path,
    channel: &str,
) -> Result<PathBuf, PluginError> {
    if !valid_channel(channel) {
        return Err(PluginError::Key {
            name: key_path.display().to_string(),
            detail: "the channel is a plain name of at most 64 characters".to_string(),
        });
    }
    let digest = Digest::of(bytes);
    let signing = load_key(key_path)?;
    let public = signing.verifying_key().to_bytes();
    let signature = signing.sign(index_payload(revision, digest, channel).as_bytes());
    let file = IndexSignatureFile {
        format: FORMAT,
        algorithm: ALGORITHM.to_string(),
        channel: channel.to_string(),
        revision,
        digest,
        public_key: hex(&public),
        signature: hex(&signature.to_bytes()),
    };
    let path = crate::index::signature_path(source);
    let text = toml::to_string_pretty(&file).map_err(|error| PluginError::Signature {
        name: source.display().to_string(),
        detail: error.to_string(),
    })?;
    grana_file::write(&path, text.as_bytes())
        .map_err(|error| PluginError::io("write", &path, error))?;
    Ok(path)
}

pub(crate) fn verify_index(
    root: &Path,
    origin: &str,
    text: Option<&str>,
    digest: Digest,
    revision: u64,
    channel: &str,
) -> Result<String, PluginError> {
    let Some(text) = text else {
        return Err(PluginError::IndexUnsigned {
            origin: origin.to_string(),
        });
    };
    let signature_file = toml::from_str::<IndexSignatureFile>(text).map_err(|error| {
        PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: format!("the signature is not valid toml: {error}"),
        }
    })?;
    if signature_file.format != FORMAT || signature_file.algorithm != ALGORITHM {
        return Err(PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: format!(
                "the signature uses format {} and algorithm {}",
                signature_file.format, signature_file.algorithm
            ),
        });
    }
    if !valid_channel(&signature_file.channel) {
        return Err(PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: "the signed channel is not a plain name".to_string(),
        });
    }
    if signature_file.channel != channel {
        return Err(PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: format!(
                "the signature names channel {}, not the requested channel {channel}",
                signature_file.channel
            ),
        });
    }
    if signature_file.revision != revision {
        return Err(PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: format!(
                "the signature names revision {}, but the index is revision {revision}",
                signature_file.revision
            ),
        });
    }
    if signature_file.digest != digest {
        return Err(PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: "the signature digest does not match the index bytes".to_string(),
        });
    }
    let public =
        parse_hex::<32>(&signature_file.public_key).ok_or_else(|| PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: "the public key holds 64 hexadecimal digits".to_string(),
        })?;
    let signature_bytes =
        parse_hex::<64>(&signature_file.signature).ok_or_else(|| PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: "the signature holds 128 hexadecimal digits".to_string(),
        })?;
    let verifying =
        VerifyingKey::from_bytes(&public).map_err(|error| PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: format!("the public key is not a valid ed25519 key: {error}"),
        })?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying
        .verify_strict(
            index_payload(revision, digest, channel).as_bytes(),
            &signature,
        )
        .map_err(|_| PluginError::IndexSignature {
            origin: origin.to_string(),
            detail: "the ed25519 signature does not match the index digest, revision or channel"
                .to_string(),
        })?;
    let file = read_trust(root)?;
    let public_hex = hex(&public);
    let key = file
        .keys
        .iter()
        .find(|key| key.public_key.eq_ignore_ascii_case(&public_hex))
        .ok_or_else(|| PluginError::Untrusted {
            name: origin.to_string(),
            public_key: public_hex.clone(),
        })?;
    if !key.channels.iter().any(|allowed| allowed == channel) {
        return Err(PluginError::Channel {
            name: origin.to_string(),
            channel: channel.to_string(),
            key: key.name.clone(),
        });
    }
    Ok(key.name.clone())
}

pub(crate) fn verify(
    root: &Path,
    manifest_path: &Path,
    manifest: &Manifest,
    digest: Digest,
    channel: Option<&str>,
    remote: bool,
) -> Result<Trust, PluginError> {
    verify_at(Some(root), manifest_path, manifest, digest, channel, remote)
}

fn verify_at(
    root: Option<&Path>,
    manifest_path: &Path,
    manifest: &Manifest,
    digest: Digest,
    channel: Option<&str>,
    remote: bool,
) -> Result<Trust, PluginError> {
    let path = signature_path(manifest_path);
    let file = read_trust_opt(root)?;
    if !path.is_file() {
        if file.require_signature || remote {
            return Err(PluginError::Unsigned {
                name: manifest.name.clone(),
                detail: match remote {
                    true => "remote sources need a trusted signature".to_string(),
                    false => "the trust policy requires a signature".to_string(),
                },
            });
        }
        return Ok(Trust::Unsigned);
    }
    let text = fs::read_to_string(&path).map_err(|error| PluginError::io("read", &path, error))?;
    let signature_file =
        toml::from_str::<SignatureFile>(&text).map_err(|error| PluginError::Signature {
            name: manifest.name.clone(),
            detail: format!("{} is not valid toml: {error}", path.display()),
        })?;
    if signature_file.format != FORMAT || signature_file.algorithm != ALGORITHM {
        return Err(PluginError::Signature {
            name: manifest.name.clone(),
            detail: format!(
                "{} uses format {} and algorithm {}",
                path.display(),
                signature_file.format,
                signature_file.algorithm
            ),
        });
    }
    if !valid_channel(&signature_file.channel) {
        return Err(PluginError::Signature {
            name: manifest.name.clone(),
            detail: "the signed channel is not a plain name".to_string(),
        });
    }
    let public =
        parse_hex::<32>(&signature_file.public_key).ok_or_else(|| PluginError::Signature {
            name: manifest.name.clone(),
            detail: "the public key holds 64 hexadecimal digits".to_string(),
        })?;
    let signature_bytes =
        parse_hex::<64>(&signature_file.signature).ok_or_else(|| PluginError::Signature {
            name: manifest.name.clone(),
            detail: "the signature holds 128 hexadecimal digits".to_string(),
        })?;
    let verifying = VerifyingKey::from_bytes(&public).map_err(|error| PluginError::Signature {
        name: manifest.name.clone(),
        detail: format!("the public key is not a valid ed25519 key: {error}"),
    })?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying
        .verify_strict(
            payload(manifest, digest, &signature_file.channel).as_bytes(),
            &signature,
        )
        .map_err(|_| PluginError::Signature {
            name: manifest.name.clone(),
            detail: "the ed25519 signature does not match the manifest, module digest or channel"
                .to_string(),
        })?;
    let public_hex = hex(&public);
    let key = file
        .keys
        .iter()
        .find(|key| key.public_key.eq_ignore_ascii_case(&public_hex))
        .ok_or_else(|| PluginError::Untrusted {
            name: manifest.name.clone(),
            public_key: public_hex.clone(),
        })?;
    if !key
        .channels
        .iter()
        .any(|allowed| allowed == &signature_file.channel)
    {
        return Err(PluginError::Channel {
            name: manifest.name.clone(),
            channel: signature_file.channel.clone(),
            key: key.name.clone(),
        });
    }
    if let Some(requested) = channel
        && requested != signature_file.channel
    {
        return Err(PluginError::ChannelMismatch {
            name: manifest.name.clone(),
            expected: requested.to_string(),
            actual: signature_file.channel.clone(),
        });
    }
    Ok(Trust::Verified {
        key: key.name.clone(),
        channel: signature_file.channel,
    })
}
