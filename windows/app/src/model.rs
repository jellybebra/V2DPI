mod probes;
mod subscriptions;

use crate::{
    connection::{self, Connection, Update},
    settings::{self, Server, Settings},
};
use probes::Probes;
pub use probes::{probe_worker, Probe};
use std::sync::mpsc::{self, Receiver};
use std::{collections::HashMap, time::SystemTime};
use std::{env, net::TcpListener, path::PathBuf, sync::mpsc::TryRecvError};
use v2dpi_update::catalog::{self, Catalog, Entry};
use v2dpi_update::routes::{BuiltIn, Routes};
use v2dpi_windows_network as network;

pub enum CatalogRequest {
    Check,
    Apply,
}

enum CatalogReply {
    Checked(bool),
    Applied(Catalog),
}

pub struct Model {
    pub settings: Settings,
    catalog: Catalog,
    pub built_in: BuiltIn,
    pending_catalog: bool,
    pub catalog_error: Option<String>,
    catalog_request: Option<Receiver<Result<CatalogReply, String>>>,
    pub enabled: bool,
    pub busy: bool,
    pub recovering: bool,
    pub checking: bool,
    pub priority_index: Option<usize>,
    pub youtube_exclusions: std::collections::BTreeMap<String, u8>,
    pub pending_server: Option<usize>,
    pub notice: Option<String>,
    connection: Option<Connection>,
    candidate: Option<Settings>,
    probes: Probes,
    subscription: Option<subscriptions::Download>,
    applying_subscription: Option<String>,
    pub subscription_checks_until: HashMap<String, SystemTime>,
    validating_server: bool,
    exiting: bool,
    stopping: bool,
    autostart: bool,
    app_dir: PathBuf,
}

// Replace the displayed rows in one save, retaining every intervening hidden row.
fn reorder_matching<T: Clone>(
    rows: &mut [T],
    keys: &[String],
    key: impl Fn(&T) -> Option<&str>,
) -> Result<(), String> {
    let mut available = std::collections::HashMap::new();
    let mut slots = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if let Some(key) = key(row) {
            available.insert(key, i);
            slots.push(i);
        }
    }
    if keys.len() != slots.len() {
        return Err("Список изменился".into());
    }
    let ordered = keys
        .iter()
        .map(|key| {
            let i = available.remove(key.as_str()).ok_or("Список изменился")?;
            Ok(rows[i].clone())
        })
        .collect::<Result<Vec<_>, String>>()?;
    for (slot, item) in slots.into_iter().zip(ordered) {
        rows[slot] = item;
    }
    Ok(())
}

impl Model {
    pub fn load() -> Result<Self, String> {
        let mut settings =
            Settings::load().map_err(|e| format!("Не удалось прочитать настройки. {e}"))?;
        let app_dir = env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("Не найдена папка приложения")?
            .to_owned();
        let autostart = settings::autostart();
        let catalog = catalog::local(&settings::directory().map_err(|e| e.to_string())?);
        // Resume the last accepted snapshot unless the application itself upgraded.
        if settings.adopt_installed_catalog(&catalog) {
            settings
                .save()
                .map_err(|e| format!("Не удалось сохранить настройки. {e}"))?;
        }
        Ok(Self {
            built_in: settings.built_in(&catalog)?,
            settings,
            catalog,
            pending_catalog: false,
            catalog_error: None,
            catalog_request: None,
            enabled: false,
            busy: false,
            recovering: false,
            checking: false,
            priority_index: None,
            youtube_exclusions: Default::default(),
            pending_server: None,
            notice: autostart.as_ref().err().cloned(),
            connection: None,
            candidate: None,
            probes: Probes::default(),
            subscription: None,
            applying_subscription: None,
            subscription_checks_until: HashMap::new(),
            validating_server: false,
            exiting: false,
            stopping: false,
            autostart: autostart.unwrap_or(false),
            app_dir,
        })
    }
    fn persist(&mut self, next: Settings) -> Result<(), String> {
        let changed = (next.routes != self.settings.routes)
            .then(|| next.built_in(&self.catalog))
            .transpose()?;
        next.save()
            .map_err(|e| format!("Не удалось сохранить настройки. {e}"))?;
        if let Some(built) = changed {
            self.built_in = built;
        }
        self.settings = next;
        Ok(())
    }
    pub fn set_appearance(
        &mut self,
        theme: settings::AppTheme,
        hide_on_startup: bool,
    ) -> Result<(), String> {
        self.persist(Settings {
            theme,
            hide_on_startup,
            ..self.settings.clone()
        })
    }
    pub fn switching_server(&self) -> bool {
        self.pending_server.is_some()
            || self
                .candidate
                .as_ref()
                .is_some_and(|next| next.cascade.enabled != self.settings.cascade.enabled)
    }

    pub fn switching_profile(&self) -> bool {
        self.candidate
            .as_ref()
            .is_some_and(|next| next.profile != self.settings.profile)
    }

    pub fn show_busy(&self) -> bool {
        self.busy && !self.switching_server() && !self.switching_profile()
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
    pub fn save_finder(&mut self, options: &v2dpi_finder::Settings) -> Result<(), String> {
        self.ready()?;
        options.validate().map_err(|e| e.to_string())?;
        let mut next = self.settings.clone();
        next.finder = options.clone();
        self.persist(next)
    }
    pub fn set_auto_switch(&mut self, enabled: bool) -> Result<(), String> {
        self.ready()?;
        if enabled == self.settings.cascade.enabled {
            return Ok(());
        }
        let mut next = self.settings.clone();
        next.cascade.enabled = enabled;
        if enabled {
            next.route()?;
        }
        self.save_catalog(next)
    }

    fn save_catalog(&mut self, mut next: Settings) -> Result<(), String> {
        if next.servers.len() < 2 {
            next.cascade.enabled = false;
        }
        if self.enabled && self.settings.server_route_changed(&next)? {
            self.apply(next)
        } else {
            self.persist(next)
        }
    }

    pub fn move_server(&mut self, from: usize, to: usize) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        self.update_server_order(|servers| {
            if from >= servers.len() || to >= servers.len() {
                return Err("Список серверов изменился".into());
            }
            let server = servers.remove(from);
            servers.insert(to, server);
            Ok(())
        })
    }

    pub fn reorder_servers(&mut self, group: Option<&str>, uris: &[String]) -> Result<(), String> {
        self.update_server_order(|servers| {
            reorder_matching(servers, uris, |s| {
                (s.subscription.as_deref() == group).then_some(s.uri.as_str())
            })
        })
    }

    fn update_server_order(
        &mut self,
        update: impl FnOnce(&mut Vec<Server>) -> Result<(), String>,
    ) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        for (rank, i) in next.priority_indices().into_iter().enumerate() {
            next.servers[i].priority = Some(rank);
        }
        let selected = next
            .selected
            .and_then(|i| next.servers.get(i))
            .map(|s| s.uri.clone());
        update(&mut next.servers)?;
        next.selected = selected.and_then(|uri| next.servers.iter().position(|s| s.uri == uri));
        self.save_catalog(next)
    }

    pub fn reorder_profiles(&mut self, keys: &[String]) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        reorder_matching(&mut next.profiles, keys, |p| {
            (!self.is_recommended(&p.key)).then_some(p.key.as_str())
        })?;
        self.persist(next)
    }

    pub fn set_priority(&mut self, order: &[String]) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        let ranks: std::collections::HashMap<_, _> =
            order.iter().enumerate().map(|(i, uri)| (uri, i)).collect();
        if ranks.len() != next.servers.len() {
            return Err("Список серверов изменился".into());
        }
        for server in &mut next.servers {
            server.priority = Some(*ranks.get(&server.uri).ok_or("Список серверов изменился")?);
        }
        self.save_catalog(next)
    }

    pub fn move_profile(&mut self, from: usize, to: usize) -> Result<(), String> {
        self.ready()?;
        let mut next = self.settings.clone();
        if from >= next.profiles.len() || to >= next.profiles.len() {
            return Err("Список профилей изменился".into());
        }
        let profile = next.profiles.remove(from);
        next.profiles.insert(to, profile);
        self.persist(next)
    }

    fn accept_warp(settings: &mut Settings) -> Result<(), String> {
        if !settings.warp_accepted
            && network::uses_exit(
                &settings.current_profile().ok_or("Выберите профиль")?.json,
                "warp",
            )?
        {
            if !crate::ui::confirm_warp() {
                return Err("Регистрация WARP отменена".into());
            }
            settings.warp_accepted = true;
        }
        Ok(())
    }

    fn connect(&mut self) -> Result<(), String> {
        if !self.settings.warp_accepted {
            let mut next = self.settings.clone();
            Self::accept_warp(&mut next)?;
            if next.warp_accepted {
                self.persist(next)?;
            }
        }
        let uri = self.settings.route()?;
        let profile = self.settings.current_profile().ok_or("Выберите профиль")?;
        network::validate_profile(&profile.json)?;
        self.notice = None;
        self.connection = Some(connection::connect(
            uri,
            profile.json.clone(),
            self.settings.port,
            self.settings
                .wireguard
                .clone()
                .filter(|_| network::uses_exit(&profile.json, "wireguard").unwrap_or(false)),
        ));
        self.busy = true;
        Ok(())
    }
    pub fn resume(&mut self) {
        if self.settings.enabled && self.connection.is_none() {
            let result = self.connect();
            self.remember_error(result);
        }
    }
    pub fn can_toggle(&self) -> bool {
        !self.exiting && (!self.busy || self.recovering)
    }

    pub fn restore_youtube(&mut self, host: String) -> Result<(), String> {
        if self.youtube_exclusions.contains_key(&host) {
            self.connection
                .as_ref()
                .ok_or("Подключение завершено")?
                .restore_youtube(host.clone())?;
            self.youtube_exclusions.remove(&host);
        }
        Ok(())
    }

    pub fn toggle(&mut self) {
        if !self.can_toggle() {
            return;
        }
        if self.connection.is_some() {
            let mut next = self.settings.clone();
            next.enabled = false;
            let result = self.persist(next);
            self.remember_error(result);
            self.stop();
        } else {
            let result = self.connect();
            self.remember_error(result);
        }
    }
    fn stop(&mut self) {
        if let Some(c) = &self.connection {
            let _ = c.stop.send(());
            self.busy = true;
            self.stopping = true;
            self.recovering = false;
        }
    }
    // The worker keeps the old session configuration until it can restore it or
    // acknowledge a successful switch. The user sees the check mark move at ACK.
    fn apply(&mut self, mut next: Settings) -> Result<(), String> {
        if !self.enabled {
            return self.persist(next);
        }
        Self::accept_warp(&mut next)?;
        let c = self.connection.as_ref().ok_or("Подключение завершилось")?;
        let uri = next.route()?;
        let config = &next.current_profile().ok_or("Выберите профиль")?.json;
        network::validate_profile(config)?;
        c.reconfigure(
            uri,
            config.clone(),
            next.port,
            next.wireguard
                .clone()
                .filter(|_| network::uses_exit(config, "wireguard").unwrap_or(false)),
        )?;
        self.candidate = Some(next);
        self.busy = true;
        Ok(())
    }
    pub fn choose_server(&mut self, index: usize, _hwnd: isize) {
        if self.ready().is_err()
            || (!self.settings.cascade.enabled && self.settings.selected == Some(index))
        {
            return;
        }
        let Some(server) = self.settings.servers.get(index) else {
            return;
        };
        self.notice = None;
        if self.enabled && self.settings.needs_vless().unwrap_or(true) {
            self.probes
                .begin(std::iter::once(server.uri.clone()), self.fast_retry());
            self.pending_server = Some(index);
            self.validating_server = true;
            self.busy = true;
            self.checking = true;
        } else {
            let mut next = self.settings.clone();
            next.selected = Some(index);
            next.cascade.enabled = false;
            let result = self.persist(next);
            self.remember_error(result);
        }
    }
    fn fast_retry(&self) -> bool {
        self.settings
            .current_profile()
            .and_then(|p| serde_json::from_str::<serde_json::Value>(&p.json).ok())
            .and_then(|p| p["fastRetry"].as_bool())
            .unwrap_or(false)
    }
    pub fn check_servers(&mut self, includes: impl Fn(&Server) -> bool) {
        if self.busy || self.checking {
            return;
        }
        self.probes.begin(
            self.settings
                .servers
                .iter()
                .filter(|s| includes(s))
                .map(|s| s.uri.clone()),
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
                next.cascade.enabled = false;
                self.save_catalog(next)
            }
            Probe::Failure(e) => Err(format!("Сервер не прошёл проверку. {e}")),
            _ => Err("Проверка сервера прервана".into()),
        };
        if !self.busy {
            self.pending_server = None;
        }
        self.remember_error(result);
    }
    pub fn poll(&mut self) {
        // A server or profile switch commits its settings when the worker acknowledges it.
        // Resolve the selected profile after that switch, before applying new rules.
        if let Some(request) = self
            .catalog_request
            .as_ref()
            .filter(|_| !self.busy && !self.exiting)
        {
            match request.try_recv() {
                Ok(Ok(reply)) => {
                    self.catalog_request = None;
                    match reply {
                        CatalogReply::Checked(available) => self.pending_catalog = available,
                        CatalogReply::Applied(catalog) => {
                            self.built_in = match catalog
                                .built_in(&self.built_in.entry.key(), self.settings.routes.clone())
                            {
                                Ok(built) => built,
                                Err(e) => {
                                    self.catalog_error = Some(e.to_string());
                                    return;
                                }
                            };
                            self.catalog = catalog;
                            self.pending_catalog = false;
                            self.apply_selected_recommendation();
                        }
                    }
                }
                Ok(Err(message)) => {
                    self.catalog_error = Some(message);
                    self.catalog_request = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.catalog_error = Some("Обновление каталога прервано".into());
                    self.catalog_request = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        while let Some(c) = &self.connection {
            let event = match c.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    Update::Ended(Err("Завершена связь с сетевым помощником".into()))
                }
            };
            match event {
                Update::Youtube(exclusions) if !self.stopping => {
                    self.youtube_exclusions = exclusions
                }
                Update::Priority(index) if !self.stopping => self.priority_index = index,
                Update::Recovering if !self.stopping => {
                    self.youtube_exclusions.clear();
                    self.recovering = true;
                    self.enabled = false;
                    self.busy = true;
                    self.priority_index = None;
                    if self.validating_server {
                        self.validating_server = false;
                        self.pending_server = None;
                    }
                }
                Update::Connected if !self.stopping => {
                    self.recovering = false;
                    self.enabled = true;
                    self.busy = self.candidate.is_some();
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
                    self.busy = self.recovering;
                    self.pending_server = None;
                    if result.is_ok() {
                        self.youtube_exclusions.clear();
                        self.priority_index = None;
                    }
                    let candidate = self.candidate.take();
                    let subscription = self.applying_subscription.take();
                    match (result, candidate) {
                        (Ok(()), Some(next)) => {
                            if let Err(err) = self.persist(next) {
                                self.notice = Some(err);
                                self.stop();
                            } else if let Some(url) = subscription {
                                self.mark_subscription_updated(url);
                            }
                        }
                        (Err(message), _) => self.notice = Some(message),
                        _ => {}
                    }
                }
                Update::Ended(result) => {
                    self.youtube_exclusions.clear();
                    let stopping = self.stopping;
                    self.connection = None;
                    self.priority_index = None;
                    self.candidate = None;
                    self.applying_subscription = None;
                    self.pending_server = None;
                    self.validating_server = false;
                    self.busy = false;
                    self.enabled = false;
                    self.stopping = false;
                    self.recovering = false;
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
        if old.is_some()
            && self.enabled
            && index.is_some_and(|i| self.settings.uses_server(i))
            && !link.is_empty()
        {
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
            priority: old.and_then(|s| s.priority),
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
        self.save_catalog(next)?;
        if let Some(uri) = changed_uri {
            self.probes.forget(&uri);
        }
        Ok(())
    }
    pub fn remove_server(&mut self, index: usize) -> Result<(), String> {
        self.ready()?;
        if self.enabled && !self.settings.cascade.enabled && self.settings.uses_server(index) {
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
        self.save_catalog(next)?;
        self.probes.forget(&removed.uri);
        Ok(())
    }
    pub fn checking_catalog(&self) -> bool {
        self.catalog_request.is_some()
    }

    pub fn catalog_update_available(&self) -> bool {
        self.pending_catalog || self.selected_recommendation_update().is_some()
    }

    pub fn request_catalog(&mut self, request: CatalogRequest) {
        if self.checking_catalog() {
            return;
        }
        match request {
            CatalogRequest::Check => self.pending_catalog = false,
            CatalogRequest::Apply if self.ready().is_err() => return,
            CatalogRequest::Apply if !self.pending_catalog => {
                self.catalog_error = None;
                self.apply_selected_recommendation();
                return;
            }
            CatalogRequest::Apply => (),
        }
        let (sender, receiver) = mpsc::channel();
        self.catalog_request = Some(receiver);
        self.catalog_error = None;
        std::thread::spawn(move || {
            let result = settings::directory()
                .map_err(|e| e.to_string())
                .and_then(|dir| {
                    match request {
                        CatalogRequest::Check => catalog::check(&dir).map(CatalogReply::Checked),
                        CatalogRequest::Apply => {
                            catalog::apply_checked(&dir).map(CatalogReply::Applied)
                        }
                    }
                    .map_err(|e| format!("{e:#}"))
                });
            let _ = sender.send(result);
        });
    }

    pub fn is_recommended(&self, key: &str) -> bool {
        key.starts_with(catalog::MANAGED_PREFIX)
    }

    pub fn profile_choices(&self) -> Vec<(String, String)> {
        std::iter::once((self.built_in.entry.key(), "Встроенный профиль".to_owned()))
            .chain(
                self.settings
                    .profiles
                    .iter()
                    .filter(|p| !self.is_recommended(&p.key))
                    .map(|p| (p.key.clone(), p.name.clone())),
            )
            .collect()
    }

    fn uses_latest(&self, entry: &Entry) -> bool {
        self.settings
            .current_profile()
            .filter(|p| p.key == entry.key())
            .is_some_and(|p| {
                serde_json::from_str::<serde_json::Value>(&p.json)
                    .is_ok_and(|document| document == entry.document)
            })
    }

    fn selected_recommendation_update(&self) -> Option<&Entry> {
        let entry = &self.built_in.entry;
        (entry.key() == self.settings.profile && !self.uses_latest(entry)).then_some(entry)
    }

    fn apply_selected_recommendation(&mut self) {
        if let Some(entry) = self.selected_recommendation_update() {
            let key = entry.key();
            // Remember the attempt with the working snapshot intact. Even if a
            // future app ships this same revision, a failed switch stays pending.
            if self.settings.catalog_revision < self.catalog.revision {
                let mut next = self.settings.clone();
                next.catalog_revision = self.catalog.revision;
                if let Err(message) = self.persist(next) {
                    self.catalog_error = Some(message);
                    return;
                }
            }
            self.choose_profile(&key);
        }
    }

    pub fn configure_profile(
        &mut self,
        routes: Routes,
        wireguard: Option<String>,
    ) -> Result<(), String> {
        self.ready()?;
        let built = self
            .catalog
            .built_in("", Some(routes))
            .map_err(|e| e.to_string())?;
        let mut next = self.settings.clone();
        if let Some(text) = wireguard {
            if text.is_empty() {
                next.wireguard = None;
            } else {
                network::validate_wireguard(&text).map_err(|e| e.to_string())?;
                next.wireguard = Some(text);
            }
        }
        if built.routes.wireguard_via.is_some() {
            next.wireguard
                .as_ref()
                .ok_or("Выберите файл .conf из Proton VPN")?;
        } else if next.wireguard != self.settings.wireguard
            && self.settings.routes.as_ref() == Some(&built.routes)
            && self.settings.profile == built.entry.key()
        {
            return self.persist(next);
        }
        next.routes = Some(built.routes);
        self.select_built_in(next, &built.entry)
    }

    fn select_built_in(&mut self, mut next: Settings, entry: &Entry) -> Result<(), String> {
        let json = entry.document.to_string();
        network::check_profile(&json, &self.app_dir)?;
        next.profile = entry.key();
        next.profiles.retain(|p| p.key != next.profile);
        next.profiles.push(settings::Profile {
            key: next.profile.clone(),
            name: entry.name().into(),
            json,
        });
        self.notice = None;
        self.apply(next)
    }

    pub fn choose_profile(&mut self, key: &str) {
        if self.ready().is_err() {
            return;
        }
        let mut next = self.settings.clone();
        let result = if self.is_recommended(key) {
            if key != self.built_in.entry.key() || self.uses_latest(&self.built_in.entry) {
                return;
            }
            self.select_built_in(next, &self.built_in.entry.clone())
        } else {
            if key == self.settings.profile || !next.profiles.iter().any(|p| p.key == key) {
                return;
            }
            next.profile = key.into();
            self.notice = None;
            self.apply(next)
        };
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
    // A failed update can leave the working snapshot behind the catalog.
    pub fn built_in_document(&self) -> Result<serde_json::Value, String> {
        let entry = &self.built_in.entry;
        if let Some(active) = self
            .settings
            .current_profile()
            .filter(|p| p.key == entry.key())
        {
            return serde_json::from_str(&active.json).map_err(|e| e.to_string());
        }
        Ok(entry.document.clone())
    }

    pub fn copy_recommended(&mut self, key: &str) -> Result<(), String> {
        self.ready()?;
        let entry = &self.built_in.entry;
        if entry.key() != key {
            return Err("Профиль не найден".into());
        }
        let mut next = self.settings.clone();
        next.copy_document(self.built_in_document()?)?;
        self.persist(next)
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

#[cfg(test)]
mod order_tests {
    use super::reorder_matching;

    #[test]
    fn reordering_one_group_preserves_hidden_rows_and_rejects_stale_requests() {
        let mut rows = vec!["a".to_string(), "hidden".to_string(), "b".to_string()];
        fn key(s: &String) -> Option<&str> {
            (s != "hidden").then_some(s.as_str())
        }
        reorder_matching(&mut rows, &["b".into(), "a".into()], key).unwrap();
        assert_eq!(rows, ["b", "hidden", "a"]);
        for stale in [
            vec!["b".into()],
            vec!["a".into(), "a".into()],
            vec!["b".into(), "hidden".into()],
        ] {
            assert!(reorder_matching(&mut rows, &stale, key).is_err());
            assert_eq!(rows, ["b", "hidden", "a"]);
        }
    }
}
