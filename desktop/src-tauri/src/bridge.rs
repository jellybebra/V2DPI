use crate::{management_page, Desktop};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

type Reply = Result<Value, String>;

#[derive(Deserialize)]
#[serde(untagged)]
enum Incoming {
    Result { id: u64, result: Value },
    Error { id: u64, error: String },
    Event { event: String, page: String },
}

pub struct NativeBridge {
    next_id: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
}

impl NativeBridge {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            waiting: Mutex::default(),
        }
    }

    pub async fn request(&self, command: &str, payload: Value) -> Reply {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, sender);
        // Keep each request on one line even when several UI commands run concurrently.
        let message = json!({ "id": id, "command": command, "payload": payload });
        let write = tokio::task::spawn_blocking(move || {
            let mut out = io::stdout().lock();
            writeln!(out, "{message}").and_then(|_| out.flush())
        })
        .await;
        if !matches!(write, Ok(Ok(()))) {
            self.waiting.lock().unwrap().remove(&id);
            return Err("Не удалось отправить запрос приложению V2DPI.".into());
        }

        match tokio::time::timeout(Duration::from_secs(60), receiver).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err("Связь с приложением V2DPI прервана.".into()),
            Err(_) => {
                self.waiting.lock().unwrap().remove(&id);
                Err("Приложение V2DPI не ответило на запрос.".into())
            }
        }
    }

    pub fn listen(app: AppHandle) {
        std::thread::spawn(move || {
            for line in io::stdin().lock().lines().map_while(Result::ok) {
                let Ok(incoming) = serde_json::from_str::<Incoming>(&line) else {
                    continue;
                };
                let desktop = app.state::<Desktop>();
                let (id, reply) = match incoming {
                    Incoming::Result { id, result } => (id, Ok(result)),
                    Incoming::Error { id, error } => (id, Err(error)),
                    Incoming::Event { event, page } => {
                        let navigate = event == "navigate" && management_page(&page);
                        if navigate || event == "show" {
                            if navigate {
                                *desktop.page.lock().unwrap() = page.clone();
                            }
                            if let Some(window) = app.get_webview_window("main") {
                                // A second tray click must not reveal a still-loading WebView.
                                if !cfg!(windows) || window.is_visible().unwrap_or(false) {
                                    let _ = window.unminimize();
                                    let _ = window.show();
                                    let _ = window.set_focus();
                                }
                                if navigate {
                                    let _ = window.emit("navigate", page);
                                }
                            }
                        }
                        continue;
                    }
                };
                if let Some(sender) = desktop
                    .native()
                    .unwrap()
                    .waiting
                    .lock()
                    .unwrap()
                    .remove(&id)
                {
                    let _ = sender.send(reply);
                };
            }
            // The management window belongs to the tray process that owns this pipe.
            app.exit(0);
        });
    }
}
