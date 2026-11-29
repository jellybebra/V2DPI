use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub const VERSION: &str = match option_env!("V2DPI_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(30 * 60);

pub struct Updater {
    receiver: Option<Receiver<Event>>,
    next_check: Instant,
    available: Option<String>,
    pub downloading: bool,
    pub download_failed: bool,
    pub status: String,
}
struct Prepared {
    install: PathBuf,
    stage: TempDir,
}
enum Event {
    Checked(Result<Option<String>, String>),
    Staged(Result<Prepared, String>),
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            receiver: None,
            next_check: Instant::now(),
            available: None,
            downloading: false,
            download_failed: false,
            status: String::new(),
        }
    }
}

impl Updater {
    pub fn working(&self) -> bool {
        self.receiver.is_some()
    }
    pub fn available(&self) -> Option<&str> {
        self.available.as_deref()
    }

    fn start(&mut self, task: impl FnOnce() -> Event + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        match thread::Builder::new()
            .name("V2DPI updates".into())
            .spawn(move || {
                let _ = tx.send(task());
            }) {
            Ok(_) => self.receiver = Some(rx),
            Err(e) => self.failed(e.to_string()),
        }
    }

    pub fn check(&mut self) {
        if self.working() {
            return;
        }
        self.download_failed = false;
        self.status = "Проверка обновлений…".into();
        self.start(|| Event::Checked(check_version()));
    }

    // The tray and Settings buttons are the only callers that can start a
    // package download. Startup, the timer and normal exit only see metadata.
    pub fn download(&mut self) {
        if self.working() {
            return;
        }
        let Some(version) = self.available.clone() else {
            return;
        };
        self.download_failed = false;
        self.downloading = true;
        self.status = format!("Загрузка версии {version}…");
        self.start(move || Event::Staged(prepare(&version)));
    }

    fn failed(&mut self, error: String) {
        self.receiver = None;
        self.download_failed = self.downloading;
        self.downloading = false;
        self.status = error;
        self.next_check = Instant::now() + RETRY;
    }

    // True means the user-requested update has launched its waiting installer.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.receiver else {
            if Instant::now() >= self.next_check {
                self.check();
            }
            return false;
        };
        let event = match rx.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Disconnected) => {
                self.failed("Проверка обновления прервана".into());
                return false;
            }
            Err(TryRecvError::Empty) => return false,
        };
        self.receiver = None;
        match event {
            Event::Checked(Ok(version)) => {
                self.status = match &version {
                    Some(v) => format!("Доступна версия {v}"),
                    None => "Установлена последняя версия".into(),
                };
                self.available = version;
                self.next_check = Instant::now() + INTERVAL;
            }
            Event::Checked(Err(e)) | Event::Staged(Err(e)) => self.failed(e),
            Event::Staged(Ok(prepared)) => {
                match installer(&prepared.install, prepared.stage.path()) {
                    Ok(()) => {
                        let _ = prepared.stage.keep();
                        self.downloading = false;
                        self.status = "Установка обновления…".into();
                        return true;
                    }
                    Err(e) => self.failed(format!("Не удалось запустить установку. {e}")),
                }
            }
        }
        false
    }
}

fn system_tool(path: &str) -> io::Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&buf[..len])).join(path))
}

fn helper(path: &Path, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let output = Command::new(path)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Не удалось запустить помощник обновлений. {e}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr)
            .trim()
            .chars()
            .take(400)
            .collect::<String>();
        return Err(if detail.is_empty() {
            "Не удалось проверить обновление".into()
        } else {
            detail
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn install_dir() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|e| e.to_string())?
        .parent()
        .map(Path::to_owned)
        .ok_or_else(|| "Не удалось определить папку V2DPI".into())
}
fn check_version() -> Result<Option<String>, String> {
    let cli = install_dir()?.join("v2dpi-update.exe");
    let version = helper(&cli, &["check".as_ref()])?;
    Ok((!version.is_empty()).then_some(version))
}
fn prepare(version: &str) -> Result<Prepared, String> {
    let install = install_dir()?;
    let cli = install.join("v2dpi-update.exe");
    let parent = install
        .parent()
        .ok_or("Распакуйте V2DPI в отдельную папку")?;
    if !install.join("update-files.json").is_file() {
        return Err("Для обновления распакуйте полную сборку V2DPI в отдельную папку".into());
    }
    let stage = tempfile::Builder::new()
        .prefix(".v2dpi-update-")
        .tempdir_in(parent)
        .map_err(|e| format!("Нет доступа для обновления рядом с папкой приложения. {e}"))?;
    let archive = stage.path().join("release.zip");
    helper(
        &cli,
        &["download".as_ref(), version.as_ref(), archive.as_os_str()],
    )?;
    let unpack = Command::new(system_tool("tar.exe").map_err(|e| e.to_string())?)
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(stage.path())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !unpack.is_ok_and(|s| s.success()) {
        return Err("Не удалось распаковать обновление".into());
    }
    fs::remove_file(archive).map_err(|e| e.to_string())?;
    if !stage.path().join("V2DPI/update-files.json").is_file() {
        return Err("Неполный пакет обновления".into());
    }
    Ok(Prepared { install, stage })
}

fn installer(install: &Path, stage: &Path) -> io::Result<()> {
    // The Windows process holding the current executable cannot replace it.
    // The script is embedded in this binary; paths are passed as data, and no
    // part of a package or release response is evaluated as PowerShell code.
    Command::new(system_tool(r"WindowsPowerShell\v1.0\powershell.exe")?)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("install-update.ps1"),
        ])
        .env("V2DPI_UPDATE_INSTALL", install)
        .env("V2DPI_UPDATE_STAGE", stage)
        .env("V2DPI_UPDATE_PARENT", std::process::id().to_string())
        .current_dir(stage.parent().unwrap())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;

    fn bundle(dir: &Path, marker: &str, executable: &[u8]) {
        fs::create_dir_all(dir.join("profiles")).unwrap();
        let files = [
            ("V2DPI.exe", executable),
            ("v2dpi-update.exe", b"fixture".as_slice()),
            ("profiles/example.json", marker.as_bytes()),
        ];
        let mut inventory = BTreeMap::new();
        for (name, content) in files {
            fs::write(dir.join(name), content).unwrap();
            inventory.insert(name, format!("{:x}", Sha256::digest(content)));
        }
        fs::write(
            dir.join("update-files.json"),
            serde_json::to_vec(&serde_json::json!({ "schema":1,"files":inventory })).unwrap(),
        )
        .unwrap();
    }

    fn run_install(install: &Path, stage: &Path) -> bool {
        // Keep the installer's filesystem and restart paths real, and replace
        // only the interactive error dialog for unattended Windows runners.
        let script = include_str!("install-update.ps1")
            .replace("Add-Type -AssemblyName System.Windows.Forms", "")
            .replace(
                "[void][Windows.Forms.MessageBox]::Show($reason,'Обновление V2DPI')",
                "[Console]::Error.WriteLine($reason)",
            );
        let output = Command::new(system_tool(r"WindowsPowerShell\v1.0\powershell.exe").unwrap())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .env("V2DPI_UPDATE_INSTALL", install)
            .env("V2DPI_UPDATE_STAGE", stage)
            .env("V2DPI_UPDATE_PARENT", "2147483000")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        if !output.status.success() {
            eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        }
        output.status.success()
    }

    #[test]
    fn discovered_version_remains_an_offer_until_the_user_clicks() {
        let (tx, rx) = mpsc::channel();
        let mut updater = Updater {
            receiver: Some(rx),
            ..Default::default()
        };
        tx.send(Event::Checked(Ok(Some("0.1.2".into()))))
            .ok()
            .unwrap();
        assert!(!updater.poll());
        assert_eq!(updater.available(), Some("0.1.2"));
        for _ in 0..3 {
            assert!(!updater.poll());
            assert!(!updater.downloading);
            assert!(!updater.working());
        }
    }

    #[test]
    fn upgrade_replaces_full_package_and_restores_after_launch_failure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("V2DPI (тест) [test]");
        let stage = temp.path().join(".v2dpi-update-fixture");
        let harmless = fs::read(system_tool("whoami.exe").unwrap()).unwrap();
        bundle(&root, "old", &harmless);
        bundle(&stage.join("V2DPI"), "new", &harmless);
        assert!(run_install(&root, &stage));
        assert!(!stage.exists());
        assert_eq!(
            fs::read(root.join("profiles/example.json")).unwrap(),
            b"new"
        );

        bundle(&stage.join("V2DPI"), "broken", b"invalid executable");
        assert!(!run_install(&root, &stage));
        assert_eq!(
            fs::read(root.join("profiles/example.json")).unwrap(),
            b"new"
        );

        bundle(&stage.join("V2DPI"), "next", &harmless);
        fs::write(root.join("personal.txt"), b"preserve").unwrap();
        assert!(!run_install(&root, &stage));
        assert_eq!(fs::read(root.join("personal.txt")).unwrap(), b"preserve");
        assert_eq!(
            fs::read(root.join("profiles/example.json")).unwrap(),
            b"new"
        );
    }
}
