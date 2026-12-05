use std::{
    env,
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath},
};

const WORKER_NAME: &str = "V2DPI.exe";

pub fn elevated() -> io::Result<bool> {
    use std::{
        mem::size_of,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use windows_sys::Win32::{
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut info as *mut TOKEN_ELEVATION).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(info.TokenIsElevated != 0)
    }
}

fn program_files() -> io::Result<PathBuf> {
    // Resolve the machine known folder through the OS, independently of the
    // portable app's working directory, environment, settings and release ZIP.
    let mut raw = null_mut();
    unsafe {
        let result = SHGetKnownFolderPath(&FOLDERID_ProgramFilesX64, 0, null_mut(), &mut raw);
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        let path = OsString::from_wide(std::slice::from_raw_parts(raw, len));
        CoTaskMemFree(raw.cast());
        Ok(path.into())
    }
}

pub fn installed_worker() -> io::Result<PathBuf> {
    let root = program_files()?;
    let relative = Path::new("V2DPI Network").join(WORKER_NAME);
    let path = root.join(&relative);
    // The MSI installs plain files under a machine-admin-owned directory.
    // Refuse to follow a redirected installation outside Program Files.
    if path.canonicalize()? != root.canonicalize()?.join(relative) {
        return Err(io::Error::other("Недопустимый путь сетевого компонента"));
    }
    Ok(path)
}

pub fn worker_for_client() -> Result<PathBuf, String> {
    let worker =
        installed_worker().map_err(|e| format!("Не удалось открыть установленный V2DPI. {e}"))?;
    let client = env::current_exe().map_err(|e| e.to_string())?;
    if client.canonicalize().map_err(|e| e.to_string())?
        != worker.canonicalize().map_err(|e| e.to_string())?
    {
        return Err("Откройте установленный V2DPI из меню «Пуск».".into());
    }
    Ok(worker)
}
