use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    ffi::OsString,
    fs, io,
    mem::size_of,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::{Com::CoCreateGuid, SystemInformation::GetSystemWindowsDirectoryW},
};

pub(crate) struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Stage {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn new(policy: &Value, network: &Path, elevated: bool) -> Result<Self> {
        let dir = if elevated {
            // Both the random name and the DACL are applied at creation. No
            // elevated file operations take place in user-controlled %TEMP%.
            secure_directory()?
        } else {
            tempfile::Builder::new()
                .prefix("V2DPI-check-")
                .tempdir()?
                .keep()
        };
        let stage = Self(dir);
        let dest = stage.path().join("lists");
        fs::create_dir(&dest)?;
        let defaults = serde_json::from_str::<Value>(include_str!("legacy-default.json"))?;
        let custom = policy["lists"].as_object().context("lists")?;
        for arg in policy["dpiArguments"].as_array().context("dpiArguments")? {
            let Some((_, name)) = arg.as_str().and_then(|s| s.split_once("[списки]/")) else {
                continue;
            };
            let target = dest.join(name);
            if target.exists() {
                continue;
            }
            if let Some(data) = custom
                .get(name)
                .or_else(|| defaults["lists"].get(name))
                .and_then(Value::as_str)
            {
                fs::write(target, data)?;
            } else {
                ensure!(
                    crate::validation::PAYLOADS.contains(&name),
                    "Недопустимое имя файла DPI"
                );
                fs::copy(network.join("lists").join(name), target)
                    .with_context(|| format!("Не удалось загрузить {name}"))?;
            }
        }
        Ok(stage)
    }
}

/// Called at worker startup before starting threads or invoking any bundled engine.
/// Neither inherited engine overrides nor a portable working directory are trusted.
pub fn prepare_worker_environment(directory: &Path) -> Result<impl Drop, String> {
    fn prepare(directory: &Path) -> Result<Stage> {
        let system = windows_directory()?;
        let temp = Stage(secure_directory()?);
        std::env::set_current_dir(directory)?;
        for (key, _) in std::env::vars_os() {
            // Windows can expose hidden drive-current-directory entries (for example `=C:`).
            if !key.as_encoded_bytes().contains(&b'=') {
                std::env::remove_var(key);
            }
        }
        std::env::set_var("SystemRoot", &system);
        std::env::set_var("WINDIR", &system);
        std::env::set_var("PATH", system.join("System32"));
        std::env::set_var("TEMP", temp.path());
        std::env::set_var("TMP", temp.path());
        Ok(temp)
    }
    prepare(directory).map_err(|e| e.to_string())
}

fn windows_directory() -> Result<PathBuf> {
    let mut path = [0u16; 32768];
    let len = unsafe { GetSystemWindowsDirectoryW(path.as_mut_ptr(), path.len() as u32) };
    ensure!(
        len > 0 && (len as usize) < path.len(),
        "Не найдена системная папка Windows"
    );
    Ok(PathBuf::from(OsString::from_wide(&path[..len as usize])))
}

fn secure_directory() -> Result<PathBuf> {
    let root = windows_directory()?.join("Temp");
    let mut guid = Default::default();
    ensure!(
        unsafe { CoCreateGuid(&mut guid) } >= 0,
        "Не удалось создать идентификатор сессии"
    );
    let dest = root.join(format!(
        "V2DPI-{:08x}{:04x}{:04x}{:016x}",
        guid.data1,
        guid.data2,
        guid.data3,
        u64::from_ne_bytes(guid.data4)
    ));
    create_private_directory(dest, false)
}

// The system directory is administrator-controlled, including the parent of the stable path.
pub(super) fn warp_device() -> Result<PathBuf> {
    Ok(
        create_private_directory(windows_directory()?.join("V2DPI-WARP"), true)?
            .join("device.json"),
    )
}

fn create_private_directory(dest: PathBuf, existing: bool) -> Result<PathBuf> {
    let wide: Vec<_> = dest.as_os_str().encode_wide().chain(Some(0)).collect();
    let acl: Vec<_> = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)\0"
        .encode_utf16()
        .collect();
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let access = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            bInheritHandle: 0,
            lpSecurityDescriptor: descriptor,
        };
        let created = CreateDirectoryW(wide.as_ptr(), &access);
        let error = io::Error::last_os_error();
        LocalFree(descriptor);
        if created == 0 && !(existing && error.kind() == io::ErrorKind::AlreadyExists) {
            return Err(error).context("Не удалось создать закрытую папку сессии");
        }
    }
    Ok(dest)
}
