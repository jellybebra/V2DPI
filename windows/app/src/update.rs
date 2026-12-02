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
    available: Option<String>,
    pub downloading: bool,
    pub download_failed: bool,
    pub status: String,
}
struct Prepared {
    version: String,
    sha256: String,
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
            available: None,
            downloading: false,
            download_failed: false,
            status: String::new(),
        }
    }
}

impl Updater {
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
        self.start(|stopping| {
            Event::Checked(
                v2dpi_update::available_update(Some(stopping)).map_err(|e| format!("{e:#}")),
            )
        });
    }

    // The tray and Settings buttons are the only callers that can start a
    // package download. Startup, the timer and normal exit only see metadata.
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
        self.start(move |stopping| {
            Event::Staged(prepare(&version, stopping, |received, total| {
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

    // True means the user-requested update has launched its waiting installer.
    pub fn poll(&mut self) -> bool {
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
        if self.stopping.load(Ordering::Acquire) {
            self.downloading = false;
            return false;
        }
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
                match setup::installer(
                    &prepared.stage.path().join(setup::MSI),
                    &prepared.sha256,
                    &prepared.version,
                )
                .and_then(|mut cmd| {
                    cmd.env("V2DPI_UPDATE_PARENT", std::process::id().to_string())
                        .spawn()
                }) {
                    Ok(_) => {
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

fn prepare(
    version: &str,
    stopping: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<Prepared, String> {
    let stage = tempfile::Builder::new()
        .prefix("v2dpi-update-")
        .tempdir()
        .map_err(|e| format!("Не удалось создать временную папку. {e}"))?;
    let sha256 = v2dpi_update::download_update_with_progress(
        version,
        &stage.path().join(setup::MSI),
        Some(stopping),
        progress,
    )
    .map_err(|e| format!("Не удалось загрузить обновление. {e:#}"))?;
    Ok(Prepared {
        version: version.to_owned(),
        sha256,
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
        assert!(!updater.poll());
        assert_eq!(updater.available(), Some("0.1.2"));
        for _ in 0..3 {
            assert!(!updater.poll());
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
            sha256: String::new(),
            stage,
        })))
        .ok()
        .unwrap();
        updater.shutdown();
        assert!(!updater.poll());
        assert!(!updater.working());
        assert!(!path.exists());
        updater.check();
        assert!(!updater.working());
    }
}
