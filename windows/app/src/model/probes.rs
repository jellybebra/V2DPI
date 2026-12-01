use std::{
    collections::{HashMap, VecDeque},
    env,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub enum Probe {
    None,
    Checking,
    Success(u64),
    Failure(String),
}

const MAX_PARALLEL: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(42);

pub fn probe_worker() -> i32 {
    let measure = || -> Result<u32, String> {
        let mut payload = Vec::new();
        std::io::stdin()
            .take(32769)
            .read_to_end(&mut payload)
            .map_err(|e| e.to_string())?;
        if payload.len() > 32768 {
            return Err("Слишком длинная ссылка".into());
        }
        let (link, retry): (String, bool) =
            serde_json::from_slice(&payload).map_err(|_| "Некорректный запрос")?;
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        v2dpi_windows_network::probe(
            &link,
            retry,
            exe.parent().ok_or("Не найдена папка приложения")?,
        )
    };
    i32::from(serde_json::to_writer(std::io::stdout().lock(), &measure()).is_err())
}

struct Running {
    uri: String,
    child: Child,
    started: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    fn launch(uri: String, retry: bool) -> Result<Self, String> {
        let child = Command::new(env::current_exe().map_err(|e| e.to_string())?)
            .arg("--probe")
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut job = Self {
            uri,
            child,
            started: Instant::now(),
        };
        let mut input = job
            .child
            .stdin
            .take()
            .ok_or("Не удалось запустить проверку")?;
        serde_json::to_writer(&mut input, &(&job.uri, retry)).map_err(|e| e.to_string())?;
        input.flush().map_err(|e| e.to_string())?;
        Ok(job)
    }

    fn result(&mut self) -> Option<Result<u32, String>> {
        if self.started.elapsed() > TIMEOUT {
            return Some(Err("Время проверки истекло".into()));
        }
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(status)) if status.success() => {
                let result = self.child.stdout.take().and_then(|out| {
                    serde_json::from_reader::<_, Result<u32, String>>(out.take(32768)).ok()
                });
                Some(
                    result.unwrap_or_else(|| Err("Не удалось прочитать результат проверки".into())),
                )
            }
            _ => Some(Err("Проверка соединения завершилась ошибкой".into())),
        }
    }
}

#[derive(Default)]
pub(super) struct Probes {
    results: HashMap<String, Probe>,
    queue: VecDeque<String>,
    running: Vec<Running>,
    retry: bool,
}

impl Probes {
    pub fn get(&self, uri: &str) -> Probe {
        self.results.get(uri).cloned().unwrap_or(Probe::None)
    }
    pub fn busy(&self) -> bool {
        !self.running.is_empty() || !self.queue.is_empty()
    }

    pub fn begin(&mut self, uris: impl Iterator<Item = String>, retry: bool) {
        self.cancel();
        self.retry = retry;
        for uri in uris {
            if matches!(
                self.results.insert(uri.clone(), Probe::Checking),
                Some(Probe::Checking)
            ) {
                continue;
            }
            self.queue.push_back(uri);
        }
    }
    pub fn cancel(&mut self) {
        self.running.clear();
        self.queue.clear();
        self.results
            .retain(|_, status| !matches!(status, Probe::Checking));
    }
    pub fn forget(&mut self, uri: &str) {
        self.queue.retain(|v| v != uri);
        self.running.retain(|job| job.uri != uri);
        self.results.remove(uri);
    }
    pub fn poll(&mut self) {
        self.running.retain_mut(|r| {
            let Some(result) = r.result() else {
                return true;
            };
            self.results.insert(
                r.uri.clone(),
                match result {
                    Ok(ms) => Probe::Success(ms.into()),
                    Err(e) => Probe::Failure(e),
                },
            );
            false
        });
        for _ in self.running.len()..MAX_PARALLEL {
            let Some(uri) = self.queue.pop_front() else {
                break;
            };
            match Running::launch(uri.clone(), self.retry) {
                Ok(job) => self.running.push(job),
                Err(e) => {
                    self.results.insert(uri, Probe::Failure(e));
                }
            }
        }
    }
}
