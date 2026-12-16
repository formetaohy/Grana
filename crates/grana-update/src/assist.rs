use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::Error;

const WAIT: &str = "--wait";
const LAUNCH: &str = "--launch";
const VERB: &str = "runas";
const PARAMETERS: &str = "-quiet -norestart";

const RESTART_REQUIRED: u32 = 3010;

const RESTART_INITIATED: u32 = 1641;

pub fn assist(arguments: &[String]) -> Result<(), Error> {
    let (setup, pid, launch) = parse(arguments)?;
    let current = std::env::current_exe().map_err(|error| Error::storage("grana", error))?;
    let publisher = crate::signature::publisher_of(&current)?;
    wait_for(pid);
    let setup = verify_setup(&publisher, &setup)?;
    let code = elevate(&setup)?;
    if code != 0 && code != RESTART_REQUIRED && code != RESTART_INITIATED {
        grana_log::error!(target: "grana::update", code, "the installer failed");
        return Err(Error::Installer {
            detail: format!("the installer exited with code {code}"),
        });
    }
    grana_log::info!(target: "grana::update", code, "the installer finished");
    let launch = verify_launch(&publisher, &launch)?;
    Command::new(&launch)
        .spawn()
        .map_err(|error| Error::storage(&launch, error))?;
    Ok(())
}

fn held(path: &Path) -> Result<PathBuf, Error> {
    std::fs::canonicalize(path).map_err(|error| Error::storage(path, error))
}

fn refused(detail: String) -> Error {
    Error::Installer { detail }
}

fn verify_setup(
    publisher: &crate::signature::PublisherKey,
    setup: &Path,
) -> Result<PathBuf, Error> {
    let staging = crate::stage::Staging::system()?;
    let root = staging.root();
    let setup = held(setup)?;
    let root = held(root)?;
    let version = setup
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .filter(|name| semver::Version::parse(name).is_ok())
        .ok_or_else(|| {
            refused(format!(
                "`{}` does not sit in a staged update directory",
                setup.display()
            ))
        })?;
    if setup.file_name().and_then(|name| name.to_str())
        != Some(format!("Grana-{version}-windows-x64-setup.exe").as_str())
        || setup.parent().and_then(|parent| parent.parent()) != Some(root.as_path())
    {
        return Err(refused(format!(
            "`{}` is not the staged installer of version {version}",
            setup.display()
        )));
    }
    crate::signature::admits(publisher, &setup)?;
    Ok(setup)
}

fn verify_launch(
    publisher: &crate::signature::PublisherKey,
    launch: &Path,
) -> Result<PathBuf, Error> {
    let root = crate::target::install_root().ok_or_else(|| {
        refused("the installed application directory is not recorded".to_string())
    })?;
    let root = held(&root)?;
    let expected = root.join(crate::stage::ENTRY);
    let launch = held(launch)?;
    if launch != expected {
        return Err(refused(format!(
            "`{}` is not the installed application",
            launch.display()
        )));
    }
    crate::signature::admits(publisher, &launch)?;
    Ok(launch)
}

fn parse(arguments: &[String]) -> Result<(PathBuf, u32, PathBuf), Error> {
    let [setup, wait, pid, launch, executable] = arguments else {
        return Err(Error::Installer {
            detail: "the updater agent takes a setup, a wait and a launch".to_string(),
        });
    };
    if wait != WAIT || launch != LAUNCH {
        return Err(Error::Installer {
            detail: "the updater agent takes a setup, a wait and a launch".to_string(),
        });
    }
    let pid = pid.parse().map_err(|_| Error::Installer {
        detail: format!("`{pid}` is not a process"),
    })?;
    Ok((PathBuf::from(setup), pid, PathBuf::from(executable)))
}

fn wait_for(process: u32) {
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, process) };
    if handle.is_null() {
        return;
    }
    unsafe {
        WaitForSingleObject(handle, INFINITE);
        CloseHandle(handle);
    }
}

fn elevate(setup: &Path) -> Result<u32, Error> {
    let file = wide(setup.as_os_str());
    let verb = wide(OsStr::new(VERB));
    let parameters = wide(OsStr::new(PARAMETERS));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.nShow = SW_HIDE;
    let started = unsafe { ShellExecuteExW(&mut info) };
    if started == 0 {
        let error = unsafe { GetLastError() };
        return Err(Error::Installer {
            detail: format!("the installer did not start (windows error {error})"),
        });
    }
    let mut code = 0;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    Ok(code)
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}
