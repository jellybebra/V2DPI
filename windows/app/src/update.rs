use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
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
    ready: Option<Prepared>,
    pub status: String,
}
struct Prepared {
    install: PathBuf,
    stage: TempDir,
    version: String,
}
enum Event {
    Downloading(String),
    Finished(Result<Option<Prepared>, String>),
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            receiver: None,
            next_check: Instant::now(),
            ready: None,
            status: String::new(),
        }
    }
}

impl Updater {
    pub fn checking(&self) -> bool {
        self.receiver.is_some()
    }
    pub fn available(&self) -> Option<&str> {
        self.ready.as_ref().map(|p| p.version.as_str())
    }

    pub fn check(&mut self) {
        if self.checking() || self.ready.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.receiver = Some(rx);
        self.status = "Проверка обновлений…".into();
        if let Err(e) = thread::Builder::new()
            .name("V2DPI updates".into())
            .spawn(move || {
                let result = prepare(&tx);
                let _ = tx.send(Event::Finished(result));
            })
        {
            self.finished(Err(e.to_string()));
        }
    }

    fn finished(&mut self, result: Result<Option<Prepared>, String>) {
        self.receiver = None;
        self.next_check = Instant::now() + if result.is_ok() { INTERVAL } else { RETRY };
        match result {
            Ok(Some(prepared)) => {
                self.status = format!("Версия {} готова к установке", prepared.version);
                self.ready = Some(prepared);
            }
            Ok(None) => self.status = "Установлена последняя версия".into(),
            Err(error) => self.status = error,
        }
    }

    pub fn poll(&mut self) {
        if let Some(rx) = &self.receiver {
            match rx.try_recv() {
                Ok(Event::Downloading(version)) => self.status = format!("Загрузка {version}…"),
                Ok(Event::Finished(result)) => self.finished(result),
                Err(TryRecvError::Disconnected) => {
                    self.finished(Err("Проверка обновлений прервана".into()))
                }
                Err(TryRecvError::Empty) => {}
            }
        } else if self.ready.is_none() && Instant::now() >= self.next_check {
            self.check();
        }
    }

    // Start the installer before exiting; if process creation fails the UI stays open.
    pub fn install(&mut self) -> Result<(), String> {
        let prepared = self.ready.as_ref().ok_or("Обновление ещё не готово")?;
        installer(&prepared.install, prepared.stage.path())
            .map_err(|e| format!("Не удалось запустить установку. {e}"))?;
        let _ = self.ready.take().unwrap().stage.keep();
        Ok(())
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

fn prepare(tx: &Sender<Event>) -> Result<Option<Prepared>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let install = exe.parent().ok_or("Не удалось определить папку V2DPI")?;
    let cli = install.join("v2dpi-update.exe");
    let version = helper(&cli, &["check".as_ref()])?;
    if version.is_empty() {
        return Ok(None);
    }
    let _ = tx.send(Event::Downloading(version.clone()));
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
    Ok(Some(Prepared {
        install: install.to_owned(),
        stage,
        version,
    }))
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
