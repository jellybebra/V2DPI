use crate::setup;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use v2dpi_update::desktop::{self, InstalledDesktop, WindowsPackage};
const RUNTIME: Option<&str> = option_env!("V2DPI_WINDOWS_RUNTIME");

fn desktop_cache() -> std::io::Result<std::path::PathBuf> {
    Ok(crate::settings::directory()?.join("desktop-updates"))
}

#[derive(PartialEq, Debug)]
pub enum UpdateEffect {
    None,
    RestartApp,
    ReloadDesktop,
}

pub const VERSION: &str = match option_env!("V2DPI_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

const INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(30 * 60);

pub struct Updater {
    progress: Arc<Mutex<Option<(u64, u64)>>>,
    receiver: Option<Receiver<Event>>,
    stopping: Arc<AtomicBool>,
    next_check: Instant,
    desktop: Option<InstalledDesktop>,
    retry_with_installer: bool,
    available: Option<String>,
    pub downloading: bool,
    pub download_failed: bool,
    pub status: String,
}
struct Prepared {
    version: String,
    package: WindowsPackage,
    stage: TempDir,
}
enum Event {
    Checked(Result<Option<String>, String>),
    Staged(Result<Prepared, String>),
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            progress: Default::default(),
            receiver: None,
            stopping: Arc::default(),
            next_check: Instant::now(),
            retry_with_installer: false,
            desktop: RUNTIME
                .and_then(|revision| desktop::installed(&desktop_cache().ok()?, revision, VERSION)),
            available: None,
            downloading: false,
            download_failed: false,
            status: String::new(),
        }
    }
}

impl Updater {
    pub fn version(&self) -> &str {
        self.desktop
            .as_ref()
            .map_or(VERSION, |window| window.version.as_str())
    }

    pub fn desktop_exe(&self) -> std::io::Result<std::path::PathBuf> {
        match &self.desktop {
            Some(window) => Ok(window.executable.clone()),
            None => Ok(std::env::current_exe()?.with_file_name("v2dpi-desktop.exe")),
        }
    }

    pub fn progress(&self) -> Option<(u64, u64)> {
        if self.downloading {
            *self.progress.lock().unwrap()
        } else {
            None
        }
    }
    pub fn working(&self) -> bool {
        self.receiver.is_some()
    }
    pub fn available(&self) -> Option<&str> {
        self.available.as_deref()
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    fn start(&mut self, task: impl FnOnce(&AtomicBool) -> Event + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let stopping = Arc::clone(&self.stopping);
        match thread::Builder::new()
            .name("V2DPI updates".into())
            .spawn(move || {
                let _ = tx.send(task(&stopping));
            }) {
            Ok(_) => self.receiver = Some(rx),
            Err(e) => self.failed(e.to_string()),
        }
    }

    pub fn check(&mut self) {
        if self.working() || self.stopping.load(Ordering::Acquire) {
            return;
        }
        self.download_failed = false;
        self.status = "Проверка обновлений…".into();
        let current = self.version().to_owned();
        self.start(move |stopping| {
            Event::Checked(
                v2dpi_update::available_update_since(&current, Some(stopping))
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }

    // Only an explicit install action downloads the package.
    pub fn download(&mut self) {
        if self.working() || self.stopping.load(Ordering::Acquire) {
            return;
        }
        let Some(version) = self.available.clone() else {
            return;
        };
        self.download_failed = false;
        self.downloading = true;
        self.status = format!("Загрузка версии {version}…");
        let progress = self.progress.clone();
        *progress.lock().unwrap() = None;
        let revision = if self.retry_with_installer {
            None
        } else {
            RUNTIME
        };
        self.start(move |stopping| {
            Event::Staged(prepare(&version, revision, stopping, |received, total| {
                *progress.lock().unwrap() = Some((received, total));
            }))
        });
    }

    fn failed(&mut self, error: String) {
        self.receiver = None;
        self.download_failed = self.downloading;
        self.downloading = false;
        self.status = error;
        self.next_check = Instant::now() + RETRY;
    }

    pub fn poll(&mut self) -> UpdateEffect {
        if let Some((received, total)) = self.progress() {
            self.status = if received == total {
                "Проверка пакета…".into()
            } else {
                format!("Загрузка {} %", received * 100 / total)
            };
        }
        let Some(rx) = &self.receiver else {
            if Instant::now() >= self.next_check {
                self.check();
            }
            return UpdateEffect::None;
        };
        let event = match rx.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Disconnected) => {
                self.failed("Проверка обновления прервана".into());
                return UpdateEffect::None;
            }
            Err(TryRecvError::Empty) => return UpdateEffect::None,
        };
        self.receiver = None;
        if self.stopping.load(Ordering::Acquire) {
            self.downloading = false;
            return UpdateEffect::None;
        }
        match event {
            Event::Checked(Ok(version)) => {
                self.status = match &version {
                    Some(v) => format!("Доступна версия {v}"),
                    None => "Установлена последняя версия".into(),
                };
                if self.available != version {
                    self.retry_with_installer = false;
                }
                self.available = version;
                self.next_check = Instant::now() + INTERVAL;
            }
            Event::Checked(Err(e)) | Event::Staged(Err(e)) => self.failed(e),
            Event::Staged(Ok(prepared)) => match self.install(prepared) {
                Ok(effect) => {
                    self.downloading = false;
                    return effect;
                }
                Err(error) => self.failed(error),
            },
        }
        UpdateEffect::None
    }

    fn install(&mut self, prepared: Prepared) -> Result<UpdateEffect, String> {
        match prepared.package {
            WindowsPackage::Desktop => {
                self.retry_with_installer = true;
                let cache = desktop_cache().map_err(|e| e.to_string())?;
                let revision = RUNTIME.ok_or("Отсутствует версия сетевого компонента")?;
                let window =
                    desktop::activate(prepared.stage.path(), &cache, revision, self.version())
                        .map_err(|e| {
                            format!("{e:#}. Повторите обновление для установки полного пакета.")
                        })?;
                self.desktop = Some(window);
                self.available = None;
                self.retry_with_installer = false;
                self.status = "Установлена последняя версия".into();
                self.next_check = Instant::now() + INTERVAL;
                Ok(UpdateEffect::ReloadDesktop)
            }
            WindowsPackage::Installer { sha256 } => {
                setup::installer(
                    &prepared.stage.path().join(setup::MSI),
                    &sha256,
                    &prepared.version,
                )
                .and_then(|mut cmd| {
                    cmd.env("V2DPI_UPDATE_PARENT", std::process::id().to_string())
                        .spawn()
                })
                .map_err(|e| format!("Не удалось запустить установку. {e}"))?;
                let _ = prepared.stage.keep();
                self.status = "Установка обновления…".into();
                Ok(UpdateEffect::RestartApp)
            }
        }
    }
}

fn prepare(
    version: &str,
    revision: Option<&str>,
    stopping: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<Prepared, String> {
    let stage = tempfile::Builder::new()
        .prefix("v2dpi-update-")
        .tempdir()
        .map_err(|e| format!("Не удалось создать временную папку. {e}"))?;
    let package = desktop::prepare_windows(version, revision, stage.path(), stopping, progress)
        .map_err(|e| format!("Не удалось загрузить обновление. {e:#}"))?;
    Ok(Prepared {
        version: version.to_owned(),
        package,
        stage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(updater.poll(), UpdateEffect::None);
        assert_eq!(updater.available(), Some("0.1.2"));
        for _ in 0..3 {
            assert_eq!(updater.poll(), UpdateEffect::None);
            assert!(!updater.downloading);
            assert!(!updater.working());
        }
    }

    #[test]
    fn quit_discards_a_staged_update_before_starting_the_installer() {
        let stage = tempfile::tempdir().unwrap();
        let path = stage.path().to_owned();
        let (tx, rx) = mpsc::channel();
        let mut updater = Updater {
            receiver: Some(rx),
            downloading: true,
            ..Default::default()
        };
        tx.send(Event::Staged(Ok(Prepared {
            version: "0.1.2".into(),
            package: WindowsPackage::Installer {
                sha256: String::new(),
            },
            stage,
        })))
        .ok()
        .unwrap();
        updater.shutdown();
        assert_eq!(updater.poll(), UpdateEffect::None);
        assert!(!updater.working());
        assert!(!path.exists());
        updater.check();
        assert!(!updater.working());
    }
}
