use super::{CatalogRequest, Context, Desktop, Manager, Probe, ViewportId};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};
use v2dpi_windows_network::YouTubeCommand;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

// A JSON string can encode one control byte as six ASCII bytes.
const MAX_PROFILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_FRAME_BYTES: u64 = (MAX_PROFILE_BYTES * 6 + 4096) as u64;

#[derive(Deserialize)]
struct Request {
    id: u64,
    command: String,
    #[serde(default)]
    payload: Value,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Action {
    SetTheme {
        theme: crate::settings::AppTheme,
    },
    SetHideOnStartup {
        enabled: bool,
    },
    ImportProfile {
        json: String,
        id: Option<String>,
    },
    ClearYoutubeStatistics,
    ClearYoutubeHistory,
    RestoreYoutube {
        host: String,
    },
    Toggle,
    Check,
    SelectServer {
        id: String,
    },
    RemoveServer {
        id: String,
        #[serde(rename = "groupId")]
        group_id: Option<String>,
    },
    AddServer {
        name: String,
        value: String,
    },
    ConfigureProfile {
        proton: Option<Value>,
        #[serde(default, rename = "removeProton")]
        remove_proton: bool,
        routes: v2dpi_update::routes::Routes,
    },
    SelectProfile {
        id: String,
    },
    CopyProfile {
        id: String,
    },
    RenameProfile {
        id: String,
        name: String,
    },
    RemoveProfile {
        id: String,
    },
    SaveProfile {
        id: String,
        json: String,
    },
    CheckProfiles,
    RefreshProfiles,
    SetAuto {
        enabled: bool,
    },
    CheckUpdate,
    InstallUpdate,
    ReorderServers {
        #[serde(rename = "groupId")]
        group_id: String,
        ids: Vec<String>,
    },
    ReorderProfiles {
        ids: Vec<String>,
    },
    SetPriority {
        ids: Vec<String>,
    },
    EditServer {
        id: String,
        name: String,
        value: String,
    },
    RefreshGroup {
        id: String,
    },
    CheckGroup {
        id: String,
    },
    CopyFound {
        id: String,
    },
    CopySubscription,
    SaveFinderOptions {
        options: v2dpi_finder::Settings,
    },
    SetPort {
        port: u16,
    },
    SetAutostart {
        enabled: bool,
    },
    AddFound {
        id: String,
    },
    OpenNative {
        page: Manager,
    },
    StartFinder,
    StopFinder,
}

// Only the tray process owns the session, DPAPI settings, and background jobs.
// Keep both sides of the pipe off its Win32 message loop.
enum Input {
    Request(Request),
    Invalid,
}

pub(super) struct Management {
    child: Child,
    incoming: Receiver<Input>,
    outgoing: SyncSender<Value>,
    pub(super) initial_page: Manager,
    ready: bool,
    launched: Instant,
}

impl Drop for Management {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Management {
    fn spawn(ctx: &Context, page: Manager, exe: std::path::PathBuf) -> std::io::Result<Self> {
        let mut child = Command::new(exe)
            .env(
                "V2DPI_AGENT_PATH",
                std::env::current_exe()?.with_file_name("v2dpi-agent.exe"),
            )
            .args(["--native-bridge", "--page", page.identifier()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (requests, incoming) = mpsc::sync_channel(16);
        let (outgoing, replies) = mpsc::sync_channel(32);
        let session = Self {
            child,
            incoming,
            outgoing,
            initial_page: page,
            ready: false,
            launched: Instant::now(),
        };
        let mut wake_on_start = Some(ctx.clone());
        std::thread::Builder::new()
            .name("V2DPI management requests".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    let read = (&mut reader)
                        .take(MAX_FRAME_BYTES)
                        .read_until(b'\n', &mut line);
                    if matches!(read, Err(_) | Ok(0)) {
                        break;
                    }
                    if line.last() != Some(&b'\n') {
                        let _ = requests.send(Input::Invalid);
                        break;
                    }
                    let Ok(request) = serde_json::from_slice(&line) else {
                        let _ = requests.send(Input::Invalid);
                        break;
                    };
                    if requests.send(Input::Request(request)).is_err() {
                        break;
                    }
                    // Don't make the first snapshot wait for the tray's 500 ms idle poll.
                    if let Some(ctx) = wake_on_start.take() {
                        ctx.request_repaint_of(ViewportId::ROOT);
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("V2DPI management responses".into())
            .spawn(move || {
                let mut writer = std::io::BufWriter::new(stdin);
                for reply in replies {
                    if serde_json::to_writer(&mut writer, &reply).is_err()
                        || writer
                            .write_all(b"\n")
                            .and_then(|_| writer.flush())
                            .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(session)
    }
}

pub(super) fn server_id(uri: &str) -> String {
    format!("{:x}", Sha256::digest(uri.as_bytes()))
}

fn proton_probe(input: Value) -> std::io::Result<Value> {
    use std::os::windows::process::CommandExt;
    let mut child = Command::new(std::env::current_exe()?.with_file_name("v2dpi-agent.exe"))
        .arg("__proton")
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let wrote = serde_json::to_writer(child.stdin.take().unwrap(), &input);
    let output = child.wait_with_output()?;
    wrote?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

impl Manager {
    fn identifier(self) -> &'static str {
        match self {
            Self::Servers => "servers",
            Self::Profiles => "profiles",
            Self::Finder => "finder",
            Self::Settings => "settings",
        }
    }
}

impl Desktop {
    pub(super) fn show_desktop(
        &mut self,
        ctx: &Context,
        page: Manager,
        navigate: bool,
    ) -> Result<(), String> {
        if let Some(window) = &mut self.management {
            if matches!(window.child.try_wait(), Ok(None)) {
                unsafe {
                    AllowSetForegroundWindow(window.child.id());
                }
                let event = if navigate { "navigate" } else { "show" };
                if window
                    .outgoing
                    .try_send(json!({"event": event, "page": page.identifier()}))
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }
        self.management = None;
        self.management = Some(
            self.updater
                .desktop_exe()
                .and_then(|exe| Management::spawn(ctx, page, exe))
                .map_err(|e| e.to_string())?,
        );
        Ok(())
    }

    pub(super) fn poll_desktop(&mut self, ctx: &Context) {
        let Some(mut session) = self.management.take() else {
            return;
        };
        if !session.ready && session.launched.elapsed() > Duration::from_secs(45) {
            self.model.notice = Some(
                "Окно управления не ответило. Проверьте установку Microsoft Edge WebView2.".into(),
            );
            self.open_native(ctx, session.initial_page);
            return;
        }
        loop {
            let req = match session.incoming.try_recv() {
                Ok(Input::Request(req)) => req,
                Ok(Input::Invalid) => {
                    self.model.notice =
                        Some("Окно управления отправило некорректный запрос".into());
                    self.open_native(ctx, session.initial_page);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    match session.child.try_wait() {
                        Ok(None) => break,
                        Ok(Some(status)) if status.success() => (),
                        _ if !self.exiting => {
                            self.model.notice = Some("Окно управления неожиданно закрылось. Проверьте установку Microsoft Edge WebView2.".into());
                            self.open_native(ctx, session.initial_page);
                        }
                        _ => (),
                    }
                    return;
                }
                Err(TryRecvError::Empty) => break,
            };
            let response = match req.command.as_str() {
                // A snapshot can arrive while WebView2 is still hidden.
                "windowReady" => {
                    session.ready = true;
                    Ok(Value::Null)
                }
                "connectionReport" => Ok(Value::String(
                    self.history.report(&self.model, self.updater.version()),
                )),
                "probeProton" => {
                    if !self.model.enabled || self.model.busy {
                        Err("Включите подключение V2DPI для проверки".to_string())
                    } else {
                        let settings = &self.model.settings;
                        let input = json!({"previous":settings.wireguard,
                            "active":settings.routes.as_ref().and_then(|r|r.wireguard_via),
                            "selection":req.payload["selection"],"hop":req.payload["hop"]});
                        let sender = session.outgoing.clone();
                        std::thread::spawn(move || {
                            let reply = match proton_probe(input) {
                                Ok(result) if result["error"].is_string() => {
                                    json!({"id":req.id,"error":result["error"]})
                                }
                                Ok(result) => json!({"id":req.id,"result":result}),
                                Err(_) => {
                                    json!({"id":req.id,"error":"Не удалось проверить сервер Proton VPN"})
                                }
                            };
                            let _ = sender.send(reply);
                        });
                        continue;
                    }
                }
                "snapshot" => Ok(self.desktop_snapshot()),
                "finderOptions" => {
                    serde_json::to_value(&self.model.settings.finder).map_err(|e| e.to_string())
                }
                "profileDocument" => self.profile_document(&req.payload).map(Value::String),
                "action" => serde_json::from_value(req.payload)
                    .map_err(|_| "Некорректная команда".to_string())
                    .and_then(|action| self.desktop_action(ctx, action))
                    .map(|()| self.desktop_snapshot()),
                _ => Err("Неизвестная команда".to_string()),
            };
            let reply = match response {
                Ok(result) => json!({"id": req.id, "result": result}),
                Err(message) => json!({"id": req.id, "error": message}),
            };
            if session.outgoing.try_send(reply).is_err() {
                return;
            }
        }
        self.management = Some(session);
    }

    fn profile_document(&self, payload: &Value) -> Result<String, String> {
        let id = payload["id"].as_str().ok_or("Укажите профиль")?;
        if id.is_empty() {
            return self.model.new_profile().map(|(_, json)| json);
        }
        let entry = &self.model.built_in.entry;
        if entry.key() == id {
            return serde_json::to_string_pretty(&self.model.built_in_document()?)
                .map_err(|e| e.to_string());
        }
        self.model.profile_json(id)
    }

    fn desktop_snapshot(&self) -> Value {
        let settings = &self.model.settings;
        let servers: Vec<_> = settings
            .servers
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (latency, probe) = match self.model.probe(i) {
                    Probe::Success(ms) => (Some(ms), None),
                    Probe::Failure(_) => (None, Some("failed")),
                    Probe::Checking => (None, Some("checking")),
                    Probe::None => (None, None),
                };
                json!({"id": server_id(&s.uri), "name": s.name,
                   "address": v2dpi_windows_network::server_endpoint(&s.uri).unwrap_or_default(),
                   "group": s.subscription.as_deref().map(v2dpi_windows_network::subscription_host),
                   "groupId": s.subscription.as_deref().map(server_id),
                   "latency": latency, "probe": probe})
            })
            .collect();
        let profiles: Vec<_> = self
            .model
            .profile_choices()
            .into_iter()
            .map(|(key, name)| {
                let recommended = self.model.is_recommended(&key);
                json!({"id": key, "name": name, "recommended": recommended,
                   "detail": if recommended { "Из каталога" } else { "Свой профиль" }})
            })
            .collect();
        let selected = if settings.cascade.enabled {
            self.model
                .priority_index
                .and_then(|rank| settings.priority_indices().get(rank).copied())
        } else {
            settings.selected
        };
        let progress = self.updater.progress();
        let refreshed_until: std::collections::HashMap<_, _> = self
            .model
            .subscription_checks_until
            .iter()
            .filter_map(|(url, until)| {
                let millis = until
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis() as u64;
                Some((server_id(url), millis))
            })
            .collect();
        json!({
            "theme": settings.theme, "hideOnStartup": settings.hide_on_startup, "connectionReport": true,
            "finder": self.finder.snapshot(&self.model),
            "port": settings.port, "autostart": self.model.autostart(),
            "selectedServer": selected.and_then(|i| servers.get(i)).map(|s| &s["id"]),
            "needsVless": settings.current_profile().is_some() && settings.needs_vless().unwrap_or(true),
            "selectedProfile": (!settings.profile.is_empty()).then_some(&settings.profile),
            "servers": servers, "profiles": profiles, "routes": self.model.built_in.routes, "proton": settings.wireguard.as_deref().and_then(v2dpi_windows_network::proton_info),
            "telegramAuto": self.model.built_in.telegram_auto,
            "catalogUpdate": {"available": self.model.catalog_update_available(),
                              "busy": self.model.checking_catalog(), "error": self.model.catalog_error},
            "refreshingGroup": self.model.refreshing_subscription().map(server_id),
            "refreshedUntil": refreshed_until,
            "youtubeExclusions": self.model.youtube.exclusions,
            "youtubeStatus": settings.current_profile()
                .and_then(|profile| serde_json::from_str::<serde_json::Value>(&profile.json).ok())
                .filter(|doc| self.model.enabled && doc["youtubeStartupRetry"] == true)
                .map(|_| &self.model.youtube),
            "enabled": self.model.enabled, "recovering": self.model.recovering, "busy": self.model.busy || self.model.downloading(),
            "checking": self.model.checking, "auto": settings.cascade.enabled,
            "priority": settings.priority_indices().into_iter().map(|i| &servers[i]["id"]).collect::<Vec<_>>(),
            "update": {"version": self.updater.version(), "status": self.updater.status,
                       "nextVersion": self.updater.available(),
                       "phase": self.updater.downloading.then(|| {
                           if progress.is_some_and(|(received, total)| received == total) { "verify" } else { "download" }
                       }),
                       "error": self.updater.download_failed.then_some(&self.updater.status),
                       "received": progress.map(|p| p.0), "total": progress.map(|p| p.1),
                       "available": self.updater.available().is_some(), "busy": self.updater.working()},
            "notice": self.model.notice,
        })
    }

    fn copy(text: &str) -> Result<(), String> {
        arboard::Clipboard::new()
            .and_then(|mut library| library.set_text(text))
            .map_err(|e| format!("Не удалось скопировать ссылку: {e}"))
    }

    fn subscription(&self, id: &str) -> Result<String, String> {
        self.model
            .settings
            .servers
            .iter()
            .filter_map(|s| s.subscription.as_deref())
            .find(|url| server_id(url) == id)
            .map(str::to_owned)
            .ok_or_else(|| "Подписка уже удалена".into())
    }

    fn server_order(&self, ids: &[String]) -> Result<Vec<String>, String> {
        let mut index: std::collections::HashMap<_, _> = self
            .model
            .settings
            .servers
            .iter()
            .map(|s| (server_id(&s.uri), &s.uri))
            .collect();
        ids.iter()
            .map(|id| {
                index
                    .remove(id)
                    .cloned()
                    .ok_or_else(|| "Список серверов изменился".into())
            })
            .collect()
    }

    fn server_index(&self, id: &str) -> Result<usize, String> {
        self.model
            .settings
            .servers
            .iter()
            .position(|s| server_id(&s.uri) == id)
            .ok_or_else(|| "Сервер уже удалён".into())
    }

    fn desktop_action(&mut self, ctx: &Context, action: Action) -> Result<(), String> {
        use Action::*;
        let hwnd = self.hwnd();
        match action {
            OpenNative { page } => self.open_native(ctx, page),
            StartFinder => self.finder.start(&mut self.model)?,
            StopFinder => self.finder.stop(),
            CheckProfiles => self.model.request_catalog(CatalogRequest::Check),
            RefreshProfiles => self.model.request_catalog(CatalogRequest::Apply),
            Toggle => self.model.toggle(),
            _ if self.model.busy => return Err("Дождитесь завершения переключения".into()),
            ClearYoutubeStatistics => self.model.youtube(YouTubeCommand::ClearStatistics)?,
            ClearYoutubeHistory => self.model.youtube(YouTubeCommand::ClearHistory)?,
            RestoreYoutube { host } => self.model.youtube(YouTubeCommand::Restore { host })?,
            SetPort { port } => self.model.set_port(port, hwnd)?,
            SetAutostart { enabled } => self.model.set_autostart(enabled)?,
            SetTheme { theme } => {
                self.model
                    .set_appearance(theme, self.model.settings.hide_on_startup)?;
                ctx.set_theme(super::theme_preference(theme));
            }
            SetHideOnStartup { enabled } => self
                .model
                .set_appearance(self.model.settings.theme, enabled)?,
            ImportProfile { id, json } => {
                if json.len() > MAX_PROFILE_BYTES {
                    return Err("Размер профиля превышает 2 МиБ".into());
                }
                if let Some(id) = id {
                    let original = self
                        .model
                        .settings
                        .profiles
                        .iter()
                        .find(|p| p.key == id && !self.model.is_recommended(&id))
                        .ok_or("Свой профиль не найден")?;
                    let mut doc: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
                    let object = doc
                        .as_object_mut()
                        .ok_or("Выберите JSON-файл профиля V2DPI.")?;
                    object.insert("name".into(), Value::String(original.name.clone()));
                    self.model.save_profile(&id, &doc.to_string(), hwnd)?;
                } else {
                    self.model.save_profile("", &json, hwnd)?;
                }
            }
            AddFound { id } => {
                let found = self.finder.result(&id)?;
                self.model.save_server(None, &found.name, &found.uri)?;
            }
            CopyFound { id } => {
                Self::copy(&self.finder.result(&id)?.uri)?;
            }
            CopySubscription => {
                Self::copy(&super::finder::Finder::subscription_link(
                    &self.model.settings.finder,
                )?)?;
            }
            SaveFinderOptions { options } => self.finder.save_options(&mut self.model, options)?,
            Check => self.model.check_servers(|_| true),
            SelectServer { id } => self.model.choose_server(self.server_index(&id)?, hwnd),
            ConfigureProfile {
                routes,
                proton,
                remove_proton,
            } => {
                let wireguard = if remove_proton {
                    Some(String::new())
                } else {
                    proton
                        .map(|selection| {
                            v2dpi_windows_network::select_proton(
                                self.model.settings.wireguard.as_deref(),
                                &selection,
                            )
                        })
                        .transpose()
                        .map_err(|e| e.to_string())?
                };
                self.model.configure_profile(routes, wireguard)?
            }
            SelectProfile { id } => {
                if !self
                    .model
                    .profile_choices()
                    .iter()
                    .any(|(key, _)| key == &id)
                {
                    return Err("Профиль уже удалён".into());
                }
                self.model.choose_profile(&id);
            }
            CopyProfile { id } if self.model.is_recommended(&id) => {
                self.model.copy_recommended(&id)?
            }
            CopyProfile { id } => self.model.duplicate_profile(&id)?,
            RenameProfile { ref id, .. }
            | RemoveProfile { ref id }
            | SaveProfile { ref id, .. }
                if self.model.is_recommended(id) =>
            {
                return Err("Для редактирования создайте копию профиля".into());
            }
            SaveProfile { id, json } => {
                if json.len() > MAX_PROFILE_BYTES {
                    return Err("Размер профиля превышает 2 МиБ".into());
                }
                if !id.is_empty() && !self.model.settings.profiles.iter().any(|p| p.key == id) {
                    return Err("Профиль уже удалён".into());
                }
                self.model.save_profile(&id, &json, hwnd)?;
            }
            RenameProfile { id, name } => self.model.rename_profile(&id, &name)?,
            RemoveProfile { id } => self.model.remove_profile(&id)?,
            RemoveServer { id, group_id } => {
                let i = self.server_index(&id)?;
                if let Some(expected) = group_id {
                    if self.model.settings.servers[i]
                        .subscription
                        .as_deref()
                        .map(server_id)
                        .as_ref()
                        != Some(&expected)
                    {
                        return Err("Подписка сервера изменилась".into());
                    }
                }
                self.model.remove_server(i)?;
            }
            AddServer { name, value } => {
                if super::managers::is_subscription(&value) {
                    self.model.import_subscription(&value)?;
                } else {
                    self.model.save_server(None, &name, &value)?;
                }
            }
            SetAuto { enabled } => {
                if enabled && self.model.settings.servers.len() < 2 {
                    return Err("Для автопереключения нужны хотя бы два сервера".into());
                }
                self.model.set_auto_switch(enabled)?;
            }
            EditServer { id, name, value } => {
                let i = self.server_index(&id)?;
                self.model.save_server(Some(i), &name, &value)?;
            }
            ReorderProfiles { ids } => self.model.reorder_profiles(&ids)?,
            ReorderServers { group_id, ids } => {
                let group = if group_id.is_empty() {
                    None
                } else {
                    Some(self.subscription(&group_id)?)
                };
                self.model
                    .reorder_servers(group.as_deref(), &self.server_order(&ids)?)?;
            }
            SetPriority { ids } => self.model.set_priority(&self.server_order(&ids)?)?,
            CheckGroup { id } if id.is_empty() => {
                self.model.check_servers(|s| s.subscription.is_none())
            }
            RefreshGroup { ref id } | CheckGroup { ref id } => {
                let url = self.subscription(id)?;
                if matches!(action, RefreshGroup { .. }) {
                    self.model.import_subscription(&url)?;
                } else {
                    self.model
                        .check_servers(|s| s.subscription.as_ref() == Some(&url));
                }
            }
            CheckUpdate => self.updater.check(),
            InstallUpdate => self.updater.download(),
        }
        Ok(())
    }
}
