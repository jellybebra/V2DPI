use super::Model;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use v2dpi_finder::{Report, Settings};

struct Search {
    child: Child,
    events: Receiver<Report>,
}
impl Drop for Search {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Search {
    fn start(settings: &Settings) -> Result<Self, String> {
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg("--find-servers")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let output = child
            .stdout
            .take()
            .ok_or("Не удалось открыть результаты поиска")?;
        let (send, events) = mpsc::channel();
        let mut job = Self { child, events };
        let stdin = job
            .child
            .stdin
            .as_mut()
            .ok_or("Не удалось передать настройки")?;
        serde_json::to_writer(&mut *stdin, settings).map_err(|e| e.to_string())?;
        stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("V2DPI server discovery".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    let Ok(report) = serde_json::from_str(&line) else {
                        break;
                    };
                    if send.send(report).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(job)
    }
}

fn result_detail(server: &v2dpi_finder::Server) -> String {
    let mut detail = format!(
        "{} · {} · {} мс",
        server.country, server.exit_ip, server.latency_ms
    );
    if let Some(speed) = server.download_mbps {
        detail.push_str(&format!(" · ↓ {speed:.1} Мбит/с"));
    }
    if let Some(speed) = server.upload_mbps {
        detail.push_str(&format!(" · ↑ {speed:.1} Мбит/с"));
    }
    detail
}

#[derive(Default)]
pub(super) struct Finder {
    report: Report,
    job: Option<Search>,
    message: String,
}
impl Finder {
    pub fn stop(&mut self) {
        if self.job.take().is_some() {
            self.report.phase = "Поиск остановлен".into();
            self.report.done = true;
        }
    }
    pub fn poll(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        loop {
            match job.events.try_recv() {
                Ok(next) => self.report = next,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.report.done {
                        self.message = "Процесс поиска завершился до получения результата".into();
                    }
                    self.job = None;
                    return;
                }
            }
        }
    }
    pub(super) fn snapshot(&self, model: &Model) -> serde_json::Value {
        let mut saved = std::collections::HashSet::new();
        if !self.report.servers.is_empty() {
            saved.extend(
                model
                    .settings
                    .servers
                    .iter()
                    .filter_map(|s| v2dpi_windows_network::server_identity(&s.uri).ok()),
            );
        }
        let results: Vec<_> = self.report.servers.iter().map(|s| serde_json::json!({
            "id": super::desktop::server_id(&s.uri), "name": s.name, "detail": result_detail(s),
            "saved": v2dpi_windows_network::server_identity(&s.uri).is_ok_and(|key| saved.contains(&key))
        })).collect();
        serde_json::json!({
            "running": self.job.is_some(), "phase": self.report.phase,
            "hasSources": model.settings.finder.sources.active().next().is_some(),
            "tested": self.report.tested, "candidates": self.report.candidates,
            "found": self.report.servers.len(), "results": results,
            "message": ([&self.report.error, &self.message, &self.report.publication]
                .into_iter().find(|msg| !msg.is_empty()))
        })
    }

    pub(super) fn result(&self, id: &str) -> Result<&v2dpi_finder::Server, String> {
        self.report
            .servers
            .iter()
            .find(|s| super::desktop::server_id(&s.uri) == id)
            .ok_or_else(|| "Результаты поиска изменились".into())
    }

    pub(super) fn save_options(&self, model: &mut Model, options: Settings) -> Result<(), String> {
        if self.job.is_some() {
            return Err("Остановите поиск, чтобы изменить настройки".into());
        }
        model.save_finder(&options)
    }

    pub(super) fn subscription_link(options: &Settings) -> Result<String, String> {
        if !options.publish {
            return Err("Публикация подписки отключена".into());
        }
        options.validate().map_err(|e| e.to_string())?;
        Ok(format!(
            "{}/s/{}",
            options.worker.trim().trim_end_matches('/'),
            options.read_token
        ))
    }

    pub(super) fn start(&mut self, model: &Model) -> Result<(), String> {
        if self.job.is_some() {
            return Err("Поиск уже выполняется".into());
        }
        model
            .settings
            .finder
            .validate_search()
            .map_err(|e| e.to_string())?;
        self.job = Some(Search::start(&model.settings.finder)?);
        self.report = Report {
            phase: "Загрузка источников…".into(),
            ..Default::default()
        };
        self.message.clear();
        Ok(())
    }
}
