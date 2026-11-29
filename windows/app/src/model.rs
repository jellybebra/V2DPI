mod probes;
mod subscriptions;

use crate::{
    connection::{self, Connection, Update},
    settings::{self, Server, Settings},
};
use probes::Probes;
pub use probes::{probe_worker, Probe};
use std::{env, net::TcpListener, path::PathBuf, sync::mpsc::TryRecvError};
use v2dpi_windows_network as network;

pub struct Model {
    pub settings: Settings,
    pub enabled: bool,
    pub busy: bool,
    pub checking: bool,
    pub pending_server: Option<usize>,
    pub notice: Option<String>,
    connection: Option<Connection>,
    candidate: Option<Settings>,
    probes: Probes,
    subscription: Option<subscriptions::Download>,
    validating_server: bool,
    exiting: bool,
    stopping: bool,
    autostart: bool,
    app_dir: PathBuf,
}

impl Model {
    pub fn load() -> Result<Self, String> {
        let settings =
            Settings::load().map_err(|e| format!("Не удалось прочитать настройки. {e}"))?;
        let app_dir = env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("Не найдена папка приложения")?
            .to_owned();
        let autostart = settings::autostart();
        Ok(Self {
            settings,
            enabled: false,
            busy: false,
            checking: false,
            pending_server: None,
            notice: autostart.as_ref().err().cloned(),
            connection: None,
            candidate: None,
            probes: Probes::default(),
            subscription: None,
            validating_server: false,
            exiting: false,
            stopping: false,
            autostart: autostart.unwrap_or(false),
            app_dir,
        })
    }
    fn persist(&mut self, next: Settings) -> Result<(), String> {
        next.save()
            .map_err(|e| format!("Не удалось сохранить настройки. {e}"))?;
        self.settings = next;
        Ok(())
    }
    fn ready(&self) -> Result<(), String> {
        if self.busy || self.exiting {
            Err("Дождитесь завершения переключения".into())
        } else {
            Ok(())
        }
    }
    fn remember_error(&mut self, result: Result<(), String>) {
        if let Err(message) = result {
            self.notice = Some(message);
        }
    }
    fn selected_uri(settings: &Settings) -> Result<String, String> {
        settings
            .selected
            .and_then(|i| settings.servers.get(i))
            .map(|s| s.uri.clone())
            .ok_or_else(|| "Добавьте VLESS-сервер в меню «Управление серверами»".into())
    }
    fn connect(&mut self, hwnd: isize) -> Result<(), String> {
        let uri = Self::selected_uri(&self.settings)?;
        let profile = self.settings.current_profile();
        network::validate_profile(&profile.json)?;
        self.notice = None;
        self.connection = Some(connection::connect(
            uri,
            profile.json.clone(),
            self.settings.port,
            hwnd,
        ));
        self.busy = true;
        Ok(())
    }
    pub fn resume(&mut self, hwnd: isize) {
        if self.settings.enabled && self.connection.is_none() {
            let result = self.connect(hwnd);
            self.remember_error(result);
        }
    }
    pub fn toggle(&mut self, hwnd: isize) {
        if self.ready().is_err() {
            return;
        }
        if self.connection.is_some() {
            let mut next = self.settings.clone();
            next.enabled = false;
            let result = self.persist(next);
            self.remember_error(result);
            self.stop();
        } else {
            let result = self.connect(hwnd);
            self.remember_error(result);
        }
    }
    fn stop(&mut self) {
        if let Some(c) = &self.connection {
            let _ = c.stop.send(());
            self.busy = true;
            self.stopping = true;
        }
    }
    // The worker keeps the old session configuration until it can restore it or
    // acknowledge a successful switch. The user sees the check mark move at ACK.
    fn apply(&mut self, next: Settings) -> Result<(), String> {
        if !self.enabled {
            return self.persist(next);
        }
        let c = self.connection.as_ref().ok_or("Подключение завершилось")?;
        let uri = Self::selected_uri(&next)?;
        let config = &next.current_profile().json;
        network::validate_profile(config)?;
        c.reconfigure(uri, config.clone(), next.port)?;
        self.candidate = Some(next);
        self.busy = true;
        Ok(())
    }
    pub fn choose_server(&mut self, index: usize, _hwnd: isize) {
        if self.ready().is_err() || self.settings.selected == Some(index) {
            return;
        }
        let Some(server) = self.settings.servers.get(index) else {
            return;
        };
        self.notice = None;
        if self.enabled {
            self.probes
                .begin(std::iter::once(server.uri.clone()), self.fast_retry());
            self.pending_server = Some(index);
            self.validating_server = true;
            self.busy = true;
            self.checking = true;
        } else {
            let mut next = self.settings.clone();
            next.selected = Some(index);
            let result = self.persist(next);
            self.remember_error(result);
        }
    }
    fn fast_retry(&self) -> bool {
        serde_json::from_str::<serde_json::Value>(&self.settings.current_profile().json)
            .ok()
            .and_then(|p| p["fastRetry"].as_bool())
            .unwrap_or(false)
    }
    pub fn check_all(&mut self) {
        if self.busy || self.checking {
            return;
        }
        self.probes.begin(
            self.settings.servers.iter().map(|s| s.uri.clone()),
            self.fast_retry(),
        );
        self.checking = self.probes.busy();
    }
    pub fn probe(&self, index: usize) -> Probe {
        self.settings
            .servers
            .get(index)
            .map(|s| self.probes.get(&s.uri))
            .unwrap_or(Probe::None)
    }
    fn poll_probes(&mut self) {
        self.probes.poll();
        self.checking = self.probes.busy();
        if !self.validating_server || self.checking {
            return;
        }
        self.validating_server = false;
        self.busy = false;
        let Some(i) = self.pending_server else { return };
        let result = match self.probe(i) {
            Probe::Success(_) => {
                let mut next = self.settings.clone();
                next.selected = Some(i);
                self.apply(next)
            }
            Probe::Failure(e) => Err(format!("Сервер не прошёл проверку. {e}")),
            _ => Err("Проверка сервера прервана".into()),
        };
        if result.is_err() {
            self.pending_server = None;
        }
        self.remember_error(result);
    }
    pub fn poll(&mut self) {
        while let Some(c) = &self.connection {
            let event = match c.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    Update::Ended(Err("Завершена связь с сетевым помощником".into()))
                }
            };
            match event {
                Update::Connected if !self.stopping => {
                    self.enabled = true;
                    self.busy = false;
                    if !self.settings.enabled {
                        let mut next = self.settings.clone();
                        next.enabled = true;
                        if let Err(err) = self.persist(next) {
                            self.notice = Some(err);
                            self.stop();
                        }
                    }
                }
                Update::Changed(result) if !self.stopping => {
                    self.busy = false;
                    self.pending_server = None;
                    let candidate = self.candidate.take();
                    match (result, candidate) {
                        (Ok(()), Some(next)) => {
                            if let Err(err) = self.persist(next) {
                                self.notice = Some(err);
                                self.stop();
                            }
                        }
                        (Err(message), _) => self.notice = Some(message),
                        _ => {}
                    }
                }
                Update::Ended(result) => {
                    let stopping = self.stopping;
                    self.connection = None;
                    self.candidate = None;
                    self.pending_server = None;
                    self.validating_server = false;
                    self.busy = false;
                    self.enabled = false;
                    self.stopping = false;
                    if !self.exiting {
                        if let Err(err) = result {
                            self.notice = Some(err);
                        } else if !stopping {
                            self.notice = Some("Подключение завершилось".into());
                        }
                        if self.settings.enabled {
                            let mut next = self.settings.clone();
                            next.enabled = false;
                            let saved = self.persist(next);
                            self.remember_error(saved);
                        }
                    }
                }
                _ => {}
            }
        }
        if !self.exiting {
            self.poll_probes();
            self.poll_subscription();
        }
    }
    pub fn shutdown(&mut self) {
        self.exiting = true;
        self.probes.cancel();
        self.validating_server = false;
        self.stop();
    }
    pub fn can_exit(&self) -> bool {
        self.exiting && self.connection.is_none()
    }

    pub fn save_server(
        &mut self,
        index: Option<usize>,
        name: &str,
        link: &str,
    ) -> Result<(), String> {
        self.ready()?;
        let link = link.trim();
        let mut next = self.settings.clone();
        let old = index
            .map(|i| next.servers.get(i).ok_or("Сервер уже удалён"))
            .transpose()?;
        if old.is_some() && self.enabled && self.settings.selected == index && !link.is_empty() {
            return Err(
                "Для замены ссылки сначала выберите другой сервер или выключите V2DPI".into(),
            );
        }
        let uri = if link.is_empty() {
            &old.ok_or("Введите ссылку VLESS")?.uri
        } else {
            link
        };
        let identity = network::server_identity(uri)?;
        if next.servers.iter().enumerate().any(|(i, s)| {
            Some(i) != index && network::server_identity(&s.uri).is_ok_and(|v| v == identity)
        }) {
            return Err("Такой сервер уже есть в списке".into());
        }
        let name = match name.trim() {
            "" if old.is_some() && link.is_empty() => return Err("Укажите название сервера".into()),
            "" => network::server_label(uri)?,
            value => value.into(),
        };
        let entry = Server {
            name,
            uri: uri.into(),
            subscription: old
                .filter(|s| s.uri == uri)
                .and_then(|s| s.subscription.clone()),
        };
        let changed_uri = old.filter(|s| s.uri != entry.uri).map(|s| s.uri.clone());
        if let Some(i) = index {
            next.servers[i] = entry;
        } else {
            next.selected.get_or_insert(next.servers.len());
            next.servers.push(entry);
        }
        self.persist(next)?;
        if let Some(uri) = changed_uri {
            self.probes.forget(&uri);
        }
        Ok(())
    }
    pub fn remove_server(&mut self, index: usize) -> Result<(), String> {
        self.ready()?;
        if self.enabled && self.settings.selected == Some(index) {
            return Err("Сначала выберите другой сервер или выключите V2DPI".into());
        }
        let mut next = self.settings.clone();
        if index >= next.servers.len() {
            return Err("Сервер уже удалён".into());
        }
        let removed = next.servers.remove(index);
        next.selected = match next.selected {
            Some(i) if i > index => Some(i - 1),
            Some(i) if i == index => (!next.servers.is_empty()).then_some(0),
            other => other,
        };
        self.persist(next)?;
        self.probes.forget(&removed.uri);
        Ok(())
    }
    pub fn choose_profile(&mut self, key: &str, _hwnd: isize) {
        if self.ready().is_err() || key == self.settings.profile {
            return;
        }
        if !self.settings.profiles.iter().any(|p| p.key == key) {
            return;
        }
        let mut next = self.settings.clone();
        next.profile = key.into();
        self.notice = None;
        let result = self.apply(next);
        self.remember_error(result);
    }
    pub fn new_profile(&self) -> Result<(String, String), String> {
        self.ready()?;
        let mut draft = self.settings.clone();
        let key = draft.new_profile()?;
        let profile = draft
            .profiles
            .iter()
            .find(|p| p.key == key)
            .ok_or("Не удалось создать профиль")?;
        Ok((String::new(), profile.json.clone()))
    }
    pub fn profile_json(&self, key: &str) -> Result<String, String> {
        self.settings
            .profiles
            .iter()
            .find(|p| p.key == key)
            .map(|p| p.json.clone())
            .ok_or("Профиль не найден".into())
    }
    pub fn save_profile(&mut self, key: &str, json: &str, _hwnd: isize) -> Result<(), String> {
        self.ready()?;
        network::check_profile(json, &self.app_dir)?;
        let mut next = self.settings.clone();
        let id = next.save_profile((!key.is_empty()).then_some(key), json)?;
        if self.enabled && id == self.settings.profile {
            self.apply(next)
        } else {
            self.persist(next)
        }
    }
    pub fn duplicate_profile(&mut self, key: &str) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        next.duplicate_profile(key)?;
        self.persist(next)
    }
    pub fn rename_profile(&mut self, key: &str, name: &str) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        next.rename_profile(key, name)?;
        self.persist(next)
    }
    pub fn remove_profile(&mut self, key: &str) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        next.remove_profile(key)?;
        self.persist(next)
    }
    pub fn set_port(&mut self, port: u16, _hwnd: isize) -> Result<(), String> {
        self.ready()?;
        if self.settings.port == port {
            return Ok(());
        }
        if port < 1024 || (41000..=42023).contains(&port) {
            return Err("Порт: 1024–65535, кроме служебных 41000–42023".into());
        }
        TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("Порт {port} недоступен. {e}"))?;
        let mut next = self.settings.clone();
        next.port = port;
        self.apply(next)
    }
    pub fn autostart(&self) -> bool {
        self.autostart
    }
    pub fn set_autostart(&mut self, enabled: bool) -> Result<(), String> {
        settings::set_autostart(enabled)?;
        self.autostart = enabled;
        Ok(())
    }
}
