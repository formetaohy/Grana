use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::{Code, Error};

pub(crate) fn run(dry_run: bool) -> Result<String, Error> {
    let layout = Layout::discover()?;
    let plan = layout.plan();
    if dry_run {
        return Ok(crate::plan::dry_run(&plan));
    }
    layout.execute()
}

struct Layout {
    exe: PathBuf,
    data: Option<PathBuf>,
    cache: Option<PathBuf>,
    wrapper: Option<PathBuf>,
    path_entry: Option<PathBuf>,
    path_entry_present: bool,
}

impl Layout {
    fn discover() -> Result<Self, Error> {
        let exe = std::env::current_exe().map_err(|error| {
            Error::hinted(
                format!("failed to locate the grana executable: {error}"),
                "check the executable path and permissions",
            )
            .coded(Code::Input)
        })?;
        let data = grana_base::dir::data();
        let cache = grana_base::dir::cache();
        let wrapper = wrapper_path(&exe);
        let (path_entry, path_entry_present) = {
            #[cfg(windows)]
            {
                match &cache {
                    Some(cache) => (Some(cache.clone()), user_path_has(cache)?),
                    None => (None, false),
                }
            }
            #[cfg(not(windows))]
            {
                (None, false)
            }
        };
        Ok(Self {
            exe,
            data,
            cache,
            wrapper,
            path_entry,
            path_entry_present,
        })
    }

    fn plan(&self) -> grana_artifact::plan::Plan {
        let fingerprint = grana_artifact::plan::Fingerprint::new("uninstall")
            .field("version", env!("CARGO_PKG_VERSION"))
            .field("executable", path_key(&self.exe))
            .field(
                "data",
                self.data.as_deref().map(path_key).unwrap_or_default(),
            )
            .field(
                "cache",
                self.cache.as_deref().map(path_key).unwrap_or_default(),
            )
            .field(
                "wrapper",
                self.wrapper.as_deref().map(path_key).unwrap_or_default(),
            )
            .field("path", self.path_entry_present.to_string())
            .finish();
        let state = grana_artifact::plan::State::of("uninstall", &self.exe, &fingerprint);
        let mut plan = grana_artifact::plan::Plan::new("uninstall", &self.exe, fingerprint, state)
            .step("remove", format!("executable {}", display_path(&self.exe)));
        for (label, path) in [
            ("data", self.data.as_deref()),
            ("cache", self.cache.as_deref()),
        ] {
            if let Some(path) = path.filter(|path| exists(path)) {
                plan = plan.step("remove", format!("{label} {}", display_path(path)));
            }
        }
        if let Some(wrapper) = &self.wrapper {
            plan = plan.step("remove", format!("wrapper {}", display_path(wrapper)));
        }
        if self.path_entry_present
            && let Some(entry) = &self.path_entry
        {
            plan = plan.step("remove", format!("path {}", display_path(entry)));
        }
        plan
    }

    #[cfg(not(windows))]
    fn execute(&self) -> Result<String, Error> {
        let mut facts = vec![format!("  executable {}", display_path(&self.exe))];
        remove_any(&self.exe)?;
        if let Some(wrapper) = &self.wrapper
            && remove_any(wrapper)?
        {
            facts.push(format!("  wrapper {}", display_path(wrapper)));
        }
        let mut removed = Vec::new();
        for (label, root) in [("data", self.data.as_ref()), ("cache", self.cache.as_ref())] {
            let Some(root) = root else {
                continue;
            };
            let key = path_key(root);
            if removed.contains(&key) {
                continue;
            }
            if remove_any(root)? {
                removed.push(key);
                facts.push(format!("  {label} {}", display_path(root)));
            }
        }
        Ok(summary(facts))
    }

    #[cfg(windows)]
    fn execute(&self) -> Result<String, Error> {
        let mut facts = vec![format!("  executable {}", display_path(&self.exe))];
        let path_removed = match &self.path_entry {
            Some(entry) if self.path_entry_present => remove_user_path(entry)?,
            _ => false,
        };
        let mut removed = Vec::new();
        for (label, root) in [("data", self.data.as_ref()), ("cache", self.cache.as_ref())] {
            let Some(root) = root else {
                continue;
            };
            let key = path_key(root);
            if removed.contains(&key) {
                continue;
            }
            if remove_root(root, &self.exe)? {
                removed.push(key);
                facts.push(format!("  {label} {}", display_path(root)));
            }
        }
        if path_removed && let Some(entry) = &self.path_entry {
            facts.push(format!("  path {}", display_path(entry)));
        }
        schedule_cleanup(self)?;
        facts.push(format!("  deferred {}", display_path(&self.exe)));
        Ok(summary(facts))
    }
}

fn summary(facts: Vec<String>) -> String {
    let mut output = format!("uninstalled grana {}\n", crate::app::update::current());
    for fact in facts {
        output.push_str(&fact);
        output.push('\n');
    }
    output
}

fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix("\\\\?\\").unwrap_or(&text).to_string()
}

fn remove_error(path: &Path, error: io::Error) -> Error {
    Error::hinted(
        format!("failed to remove {}: {error}", display_path(path)),
        "check write permissions and run grana uninstall again",
    )
    .coded(Code::Output)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(windows)]
fn path_key(path: &Path) -> String {
    display_path(path)
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

#[cfg(not(windows))]
fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(not(windows))]
fn same_path(left: &Path, right: &Path) -> bool {
    let left = fs::canonicalize(left).unwrap_or_else(|_| left.to_path_buf());
    let right = fs::canonicalize(right).unwrap_or_else(|_| right.to_path_buf());
    path_key(&left) == path_key(&right)
}

#[cfg(not(windows))]
fn wrapper_path(exe: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let wrapper = PathBuf::from(home).join(".local").join("bin").join("grana");
    let text = fs::read_to_string(&wrapper).ok()?;
    let target = text
        .strip_prefix("#!/bin/sh\nexec \"")?
        .strip_suffix("\" \"$@\"\n")?;
    same_path(Path::new(target), exe).then_some(wrapper)
}

#[cfg(windows)]
fn wrapper_path(_exe: &Path) -> Option<PathBuf> {
    None
}

#[cfg(not(windows))]
fn remove_any(path: &Path) -> Result<bool, Error> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(remove_error(path, error)),
    };
    let outcome = if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    outcome.map_err(|error| remove_error(path, error))?;
    Ok(true)
}

#[cfg(windows)]
fn path_within(root: &Path, child: &Path) -> bool {
    let root = path_key(root);
    let child = path_key(child);
    child == root
        || child
            .strip_prefix(&root)
            .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(windows)]
fn remove_root(root: &Path, exe: &Path) -> Result<bool, Error> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(remove_error(root, error)),
    };
    if !metadata.is_dir() {
        fs::remove_file(root).map_err(|error| remove_error(root, error))?;
        return Ok(true);
    }
    if path_within(root, exe) {
        prune_directory(root, exe)?;
    } else {
        fs::remove_dir_all(root).map_err(|error| remove_error(root, error))?;
    }
    Ok(true)
}

#[cfg(windows)]
fn prune_directory(directory: &Path, keep: &Path) -> Result<(), Error> {
    let keep_key = path_key(keep);
    let entries = fs::read_dir(directory).map_err(|error| remove_error(directory, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| remove_error(directory, error))?;
        let path = entry.path();
        if path_key(&path) == keep_key {
            continue;
        }
        if path_within(&path, keep) {
            prune_directory(&path, keep)?;
            continue;
        }
        let metadata = fs::symlink_metadata(&path).map_err(|error| remove_error(&path, error))?;
        let outcome = if metadata.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        outcome.map_err(|error| remove_error(&path, error))?;
    }
    Ok(())
}

#[cfg(windows)]
fn schedule_cleanup(layout: &Layout) -> Result<(), Error> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use base64::Engine;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let script = cleanup_script(layout);
    let encoded = base64::engine::general_purpose::STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>(),
    );
    let powershell = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .map(|root| {
            root.join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .unwrap_or_else(|| PathBuf::from("powershell.exe"));
    let child = Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-EncodedCommand",
            &encoded,
        ])
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|error| {
            Error::hinted(
                format!("failed to schedule executable removal: {error}"),
                "remove the grana executable manually after this process exits",
            )
            .coded(Code::Output)
        })?;
    drop(child);
    Ok(())
}

#[cfg(windows)]
fn powershell_literal(path: &Path) -> String {
    format!("'{}'", display_path(path).replace('\'', "''"))
}

#[cfg(windows)]
fn cleanup_script(layout: &Layout) -> String {
    let pid = std::process::id();
    let exe = powershell_literal(&layout.exe);
    let mut script = format!(
        "$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; \
         if ($p) {{ try {{ $p.WaitForExit() }} catch {{}} }}; \
         for ($i = 0; $i -lt 50; $i++) {{ \
           Remove-Item -LiteralPath {exe} -Force -ErrorAction SilentlyContinue; \
           if (-not (Test-Path -LiteralPath {exe})) {{ break }}; \
           Start-Sleep -Milliseconds 100 \
         }};"
    );
    for path in [layout.data.as_ref(), layout.cache.as_ref()]
        .into_iter()
        .flatten()
    {
        script.push_str(&format!(
            "Remove-Item -LiteralPath {} -Recurse -Force -ErrorAction SilentlyContinue;",
            powershell_literal(path)
        ));
    }
    script
}

#[cfg(windows)]
mod windows {
    use std::ptr;

    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, LPARAM, WIN32_ERROR,
    };
    use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    use super::{Code, Error, Path};

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn error(action: &str, status: WIN32_ERROR) -> Error {
        let detail = std::io::Error::from_raw_os_error(status as i32);
        Error::hinted(
            format!("failed to {action} the user PATH: {detail}"),
            "check access to HKEY_CURRENT_USER\\Environment and run grana uninstall again",
        )
        .coded(Code::Output)
    }

    fn open_key(access: u32) -> Result<Key, Error> {
        let name = wide("Environment");
        let mut raw: HKEY = ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, access, &mut raw) };
        if status != ERROR_SUCCESS {
            return Err(error("open", status));
        }
        Ok(Key(raw))
    }

    fn read_user_path() -> Result<Option<(String, REG_VALUE_TYPE)>, Error> {
        let key = open_key(KEY_QUERY_VALUE)?;
        let name = wide("Path");
        let mut kind: REG_VALUE_TYPE = 0;
        let mut size: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                ptr::null(),
                &mut kind,
                ptr::null_mut(),
                &mut size,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(error("read", status));
        }
        let mut buffer: Vec<u16> = vec![0; (size as usize).div_ceil(2) + 1];
        let mut actual = (buffer.len() * 2) as u32;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                ptr::null(),
                &mut kind,
                buffer.as_mut_ptr().cast::<u8>(),
                &mut actual,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error("read", status));
        }
        let units = (actual as usize / 2).min(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..units]);
        Ok(Some((text.trim_end_matches('\0').to_string(), kind)))
    }

    fn write_user_path(value: &str, kind: REG_VALUE_TYPE) -> Result<(), Error> {
        let key = open_key(KEY_SET_VALUE)?;
        let name = wide("Path");
        let data: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let kind = if kind == REG_EXPAND_SZ {
            REG_EXPAND_SZ
        } else {
            REG_SZ
        };
        let status = unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                kind,
                data.as_ptr().cast::<u8>(),
                (data.len() * 2) as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(error("write", status));
        }
        Ok(())
    }

    fn broadcast_environment() {
        let text = wide("Environment");
        let mut result: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                text.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                5000,
                &mut result,
            );
        }
    }

    fn expand(value: &str) -> String {
        let source = wide(value);
        let needed = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), ptr::null_mut(), 0) };
        if needed == 0 {
            return value.to_string();
        }
        let mut buffer = vec![0u16; needed as usize];
        let written =
            unsafe { ExpandEnvironmentStringsW(source.as_ptr(), buffer.as_mut_ptr(), needed) };
        if written == 0 || written > needed {
            return value.to_string();
        }
        String::from_utf16_lossy(&buffer[..written as usize - 1])
    }

    fn normalized_entry(value: &str) -> String {
        let trimmed = value.trim().trim_matches('"');
        let expanded = expand(trimmed);
        let slashed = expanded.replace('/', "\\");
        let without_prefix = slashed.strip_prefix("\\\\?\\").unwrap_or(&slashed);
        without_prefix.trim_end_matches('\\').to_lowercase()
    }

    fn strip_path_entry(value: &str, target: &Path) -> Option<String> {
        let target = normalized_entry(&target.to_string_lossy());
        let mut changed = false;
        let kept = value
            .split(';')
            .filter(|entry| {
                let remove = !entry.is_empty() && normalized_entry(entry) == target;
                if remove {
                    changed = true;
                }
                !remove
            })
            .collect::<Vec<_>>();
        changed.then(|| kept.join(";"))
    }

    pub(super) fn present(target: &Path) -> Result<bool, Error> {
        Ok(read_user_path()?.is_some_and(|(value, _)| strip_path_entry(&value, target).is_some()))
    }

    pub(super) fn remove(target: &Path) -> Result<bool, Error> {
        let Some((value, kind)) = read_user_path()? else {
            return Ok(false);
        };
        let Some(next) = strip_path_entry(&value, target) else {
            return Ok(false);
        };
        write_user_path(&next, kind)?;
        broadcast_environment();
        Ok(true)
    }
}

#[cfg(windows)]
fn user_path_has(path: &Path) -> Result<bool, Error> {
    windows::present(path)
}

#[cfg(windows)]
fn remove_user_path(path: &Path) -> Result<bool, Error> {
    windows::remove(path)
}
