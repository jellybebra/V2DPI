use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath},
};

const WORKER_NAME: &str = "V2DPI-worker.exe";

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

pub fn install_notice() -> String {
    format!(
        "Установите сетевой компонент V2DPI {} для этой сборки и повторите подключение.",
        crate::update::VERSION
    )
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

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let count = file.read(&mut buf)?;
        if count == 0 {
            break;
        }
        hash.update(&buf[..count]);
    }
    Ok(hash.finalize().into())
}

pub fn matches_build(image: &Path, installed: &Path) -> io::Result<bool> {
    Ok(fs::metadata(image)?.len() == fs::metadata(installed)?.len()
        && digest(image)? == digest(installed)?)
}

pub fn worker_for_client() -> Result<PathBuf, String> {
    let worker = installed_worker().map_err(|_| install_notice())?;
    let client = env::current_exe().map_err(|e| e.to_string())?;
    if !matches_build(&client, &worker).map_err(|e| e.to_string())? {
        return Err(install_notice());
    }
    Ok(worker)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_build_requires_identical_contents() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("V2DPI.exe");
        let b = dir.path().join(WORKER_NAME);
        fs::write(&a, b"original").unwrap();
        fs::copy(&a, &b).unwrap();
        assert!(matches_build(&a, &b).unwrap());
        fs::write(&a, b"tampered").unwrap();
        assert!(!matches_build(&a, &b).unwrap());
    }
}
