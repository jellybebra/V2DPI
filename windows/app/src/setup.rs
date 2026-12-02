use std::{
    ffi::OsString,
    io,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use windows_sys::Win32::System::{
    SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
};

pub const MSI: &str = v2dpi_update::WINDOWS_INSTALLER;

fn powershell() -> io::Result<PathBuf> {
    let mut buffer = [0; 32768];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..len]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe"))
}

// Both callers run as the desktop user. Windows Installer owns elevation and rollback.
pub fn installer(msi: &Path, sha256: &str, version: &str) -> io::Result<Command> {
    let shell = powershell()?;
    let mut cmd = Command::new(&shell);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        include_str!("install-update.ps1"),
    ])
    .env("V2DPI_MSI", msi)
    .env("V2DPI_MSI_HASH", sha256)
    .env("V2DPI_NEXT_VERSION", version)
    .env_remove("V2DPI_UPDATE_PARENT")
    .env_remove("V2DPI_LEGACY_EXE")
    .env_remove("V2DPI_BACKGROUND")
    .current_dir(shell.parent().unwrap())
    .creation_flags(CREATE_NO_WINDOW)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    Ok(cmd)
}
