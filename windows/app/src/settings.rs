use super::wide;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    ptr, slice,
};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_INVALID_DATA, ERROR_SUCCESS},
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
    },
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<usize>,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cascade {
    pub enabled: bool,
    #[serde(rename = "servers", skip_serializing)]
    legacy_keys: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub key: String,
    pub name: String,
    pub json: String,
}

impl Profile {
    pub fn connection_json(
        &self,
        route: &v2dpi_windows_network::ServerRoute,
    ) -> Result<String, String> {
        route.connection_profile(
            &self.json,
            self.key.starts_with(v2dpi_update::catalog::MANAGED_PREFIX),
        )
    }

    // Keep the installed rules even if an update failed. A historical
    // template name must not appear in exports or count as a rules update.
    pub fn built_in_document(&self, entry: &v2dpi_update::catalog::Entry) -> Result<Value, String> {
        let mut document: Value = serde_json::from_str(&self.json).map_err(|e| e.to_string())?;
        let name = document.get_mut("name").ok_or("Нет имени профиля")?;
        *name = entry.name().into();
        Ok(document)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: AppTheme,
    pub hide_on_startup: bool,
    pub warp_accepted: bool,
    pub wireguard: Option<String>,
    pub servers: Vec<Server>,
    pub selected: Option<usize>,
    pub cascade: Cascade,
    pub finder: v2dpi_finder::Settings,
    pub profile: String,
    pub routes: Option<v2dpi_update::routes::Routes>,
    pub profiles: Vec<Profile>,
    pub port: u16,
    pub enabled: bool,
    // Last catalog considered, including updates rejected by the running session.
    pub(crate) catalog_revision: u64,
}

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppTheme {
    Light,
    Dark,
    #[default]
    System,
}

// Older Windows settings stored only the selected filename. These snapshots are
// private migration data and are never offered in the recommended catalog.
fn legacy_profile(key: &str) -> Option<&'static str> {
    match key {
        "default.json" => Some(include_str!("../../network/src/legacy-default.json")),
        "github-assets-vless.json" => {
            Some(include_str!("../legacy-profiles/github-assets-vless.json"))
        }
        "youtube-vless.json" => Some(include_str!("../legacy-profiles/youtube-vless.json")),
        "youtube-short-window.json" => {
            Some(include_str!("../legacy-profiles/youtube-short-window.json"))
        }
        "youtube-autocache.json" => Some(include_str!("../legacy-profiles/youtube-autocache.json")),
        "youtube-skip-local-caches.json" => Some(include_str!(
            "../legacy-profiles/youtube-skip-local-caches.json"
        )),
        "youtube-3ggl-direct.json" => {
            Some(include_str!("../legacy-profiles/youtube-3ggl-direct.json"))
        }
        "all-except-ru-vless.json" => {
            static ORIGINAL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                v2dpi_windows_network::builtin_profile("all-except-ru-vless.json").unwrap()
            });
            Some(ORIGINAL.as_str())
        }
        _ => None,
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: AppTheme::System,
            hide_on_startup: true,
            warp_accepted: false,
            wireguard: None,
            servers: Vec::new(),
            selected: None,
            cascade: Cascade::default(),
            finder: Default::default(),
            profile: String::new(),
            routes: None,
            profiles: Vec::new(),
            port: 49956,
            enabled: false,
            catalog_revision: 0,
        }
    }
}

fn path() -> io::Result<PathBuf> {
    Ok(directory()?.join("settings.dat"))
}

pub fn directory() -> io::Result<PathBuf> {
    let directory = env::var_os("V2DPI_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| env::var_os("LOCALAPPDATA").map(|s| PathBuf::from(s).join("V2DPI")))
        .ok_or_else(|| io::Error::other("Не удалось определить папку данных пользователя"))?;
    Ok(directory)
}

fn protect(input: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    let value = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len()).map_err(io::Error::other)?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut encoded = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let result = if encrypt {
            CryptProtectData(
                &value,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut encoded,
            )
        } else {
            CryptUnprotectData(
                &value,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut encoded,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        let bytes = slice::from_raw_parts(encoded.pbData, encoded.cbData as usize).to_vec();
        LocalFree(encoded.pbData.cast());
        Ok(bytes)
    }
}

impl Settings {
    pub fn priority_indices(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.servers.len()).collect();
        order.sort_by_key(|&i| self.servers[i].priority.unwrap_or(usize::MAX));
        order
    }

    pub fn needs_vless(&self) -> Result<bool, String> {
        self.current_profile().map_or(Ok(true), |p| {
            v2dpi_windows_network::uses_exit(&p.json, "vless")
        })
    }

    pub fn uses_server(&self, index: usize) -> bool {
        index < self.servers.len()
            && (self.cascade.enabled || self.selected == Some(index))
            && self.needs_vless().unwrap_or(true)
    }

    pub fn route(&self) -> Result<v2dpi_windows_network::ServerRoute, String> {
        use v2dpi_windows_network::ServerRoute;
        if !self.needs_vless()? {
            return Ok(ServerRoute::WithoutServer);
        }
        if !self.cascade.enabled {
            return Ok(self
                .selected
                .and_then(|i| self.servers.get(i))
                .map(|s| ServerRoute::Single(s.uri.clone()))
                .unwrap_or(ServerRoute::WithoutServer));
        }
        let route = ServerRoute::Priority(
            self.priority_indices()
                .into_iter()
                .map(|i| self.servers[i].uri.clone())
                .collect(),
        );
        route.parse().map_err(|e| e.to_string())?;
        Ok(route)
    }

    pub fn server_route_changed(&self, next: &Self) -> Result<bool, String> {
        use v2dpi_windows_network::{server_identity, ServerRoute};
        // A valid priority route has at least two nodes. Display order, labels
        // and equivalent encodings of the same server don't change the route.
        fn links(route: &ServerRoute) -> &[String] {
            match route {
                ServerRoute::WithoutServer => &[],
                ServerRoute::Single(link) => std::slice::from_ref(link),
                ServerRoute::Priority(links) => links,
            }
        }
        let current = self.route()?;
        let proposed = next.route()?;
        let (before, after) = (links(&current), links(&proposed));
        if before.len() != after.len() {
            return Ok(true);
        }
        for (old, new) in before.iter().zip(after) {
            if old != new && server_identity(old)? != server_identity(new)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn fresh() -> io::Result<Self> {
        let mut fresh = Self::default();
        let catalog = v2dpi_update::catalog::bundled();
        let built = fresh.built_in(&catalog).map_err(io::Error::other)?;
        fresh.routes = Some(built.routes);
        let entry = built.entry;
        fresh.profile = entry.key();
        fresh.profiles.push(Profile {
            key: entry.key(),
            name: entry.name().into(),
            json: entry.document.to_string(),
        });
        fresh.catalog_revision = catalog.revision;
        Ok(fresh)
    }

    pub fn load(confirm_reset: impl FnOnce(&Path) -> bool) -> io::Result<Option<Self>> {
        Self::load_from(&path()?, confirm_reset)
    }

    fn load_from(
        file: &Path,
        confirm_reset: impl FnOnce(&Path) -> bool,
    ) -> io::Result<Option<Self>> {
        let data = match fs::read(file) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Self::fresh().map(Some),
            Err(e) => return Err(e),
        };
        match protect(&data, false) {
            Ok(plain) => return Self::from_data(&plain).map(Some),
            Err(e) if e.raw_os_error() == Some(ERROR_INVALID_DATA as i32) => {}
            Err(e) => return Err(e),
        }

        // The original Windows account may still be able to open this file.
        let mut backup = file.with_extension("dat.bak");
        let mut index = 1;
        while backup.try_exists()? {
            backup = file.with_extension(format!("dat.{index}.bak"));
            index += 1;
        }
        if !confirm_reset(&backup) {
            return Ok(None);
        }
        let fresh = Self::fresh()?;
        if fs::read(file)? != data {
            return Err(io::Error::other(
                "Файл настроек изменился. Перезапустите V2DPI.",
            ));
        }
        // Do not replace a backup created while the dialog was open.
        if unsafe {
            MoveFileExW(
                wide(file).as_ptr(),
                wide(&backup).as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        } == 0
        {
            return Err(io::Error::other(format!(
                "Не удалось сохранить исходный файл. {}",
                io::Error::last_os_error()
            )));
        }
        Ok(Some(fresh))
    }

    fn from_data(data: &[u8]) -> io::Result<Self> {
        let mut state: Self = serde_json::from_slice(data)?;
        state.deduplicate_servers();
        if !state.cascade.legacy_keys.is_empty() {
            use sha2::{Digest, Sha256};
            let ranks: HashMap<_, _> = std::mem::take(&mut state.cascade.legacy_keys)
                .into_iter()
                .enumerate()
                .map(|(i, k)| (k, i))
                .collect();
            for server in &mut state.servers {
                if let Ok(identity) = v2dpi_windows_network::server_identity(&server.uri) {
                    let key = format!("{:x}", Sha256::digest(identity.as_bytes()));
                    server.priority = ranks.get(&key).copied();
                }
            }
        }
        if state.servers.len() < 2 {
            state.cascade.enabled = false;
        }
        if state.selected.is_none_or(|i| i >= state.servers.len()) {
            state.selected = (!state.servers.is_empty()).then_some(0);
        }
        state.migrate_catalog();
        if state.current_profile().is_none() {
            state.profile.clear();
            state.enabled = false;
        }
        if state.port < 1024 {
            state.port = 49956;
        }
        Ok(state)
    }

    pub fn deduplicate_servers(&mut self) {
        let mut positions = HashMap::<String, usize>::new();
        let selected = self.selected.take();
        for (old_index, server) in std::mem::take(&mut self.servers).into_iter().enumerate() {
            let identity = v2dpi_windows_network::server_identity(&server.uri).ok();
            let index = if let Some(&index) = identity.as_ref().and_then(|id| positions.get(id)) {
                // Preserve the user's name and ownership for a manually added server.
                if self.servers[index].subscription.is_some() && server.subscription.is_none() {
                    self.servers[index] = server;
                }
                index
            } else {
                let index = self.servers.len();
                if let Some(id) = identity {
                    positions.insert(id, index);
                }
                self.servers.push(server);
                index
            };
            if selected == Some(old_index) {
                self.selected = Some(index);
            }
        }
    }

    pub fn current_profile(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.key == self.profile)
    }

    pub fn built_in(
        &self,
        catalog: &v2dpi_update::catalog::Catalog,
    ) -> Result<v2dpi_update::routes::BuiltIn, String> {
        let prefix = v2dpi_update::catalog::MANAGED_PREFIX;
        let key = if self.profile.starts_with(prefix) {
            &self.profile
        } else {
            self.profiles
                .iter()
                .rev()
                .find(|p| p.key.starts_with(prefix))
                .map_or("", |p| p.key.as_str())
        };
        catalog
            .built_in(key, self.routes.clone())
            .map_err(|e| e.to_string())
    }

    pub fn adopt_installed_catalog(&mut self, catalog: &v2dpi_update::catalog::Catalog) -> bool {
        // A downloaded catalog can already be on disk before validation or the
        // worker's reply. Only an application upgrade can migrate a snapshot here.
        if self.catalog_revision >= catalog.revision
            || catalog.revision != v2dpi_update::catalog::bundled().revision
        {
            return false;
        }
        if self
            .profile
            .starts_with(v2dpi_update::catalog::MANAGED_PREFIX)
        {
            let Ok(built) = self.built_in(catalog) else {
                return false;
            };
            if let Some(profile) = self
                .profiles
                .iter_mut()
                .find(|p| p.key == built.entry.key())
            {
                profile.name = built.entry.name().to_owned();
                profile.json = built.entry.document.to_string();
            }
        }
        self.catalog_revision = catalog.revision;
        true
    }

    fn migrate_catalog(&mut self) {
        const RETIRED: &str = "recommended:githubassets-vless";
        const REPLACEMENT: &str = "recommended:youtube-3ggl-direct";
        if let Some(i) = self.profiles.iter().position(|p| p.key == RETIRED) {
            let mut snapshot = self.profiles.remove(i);
            if self.profile == RETIRED {
                // Preserve the applied rules until the regular catalog update succeeds.
                self.profiles.retain(|p| p.key != REPLACEMENT);
                snapshot.key = REPLACEMENT.into();
                self.profiles.push(snapshot);
                self.profile = REPLACEMENT.into();
            }
        }
        if self.profiles.is_empty() {
            if let Some(json) = legacy_profile(&self.profile) {
                let value: Value = serde_json::from_str(json).expect("legacy profile");
                self.profiles.push(Profile {
                    key: self.profile.clone(),
                    name: value["name"].as_str().expect("legacy profile name").into(),
                    json: json.into(),
                });
            }
        }
        // Built-ins could be edited in place. Keep active and modified snapshots.
        self.profiles.retain(|p| {
            if p.key == self.profile {
                return true;
            }
            let Some(original) = legacy_profile(&p.key) else {
                return true;
            };
            if p.json.lines().eq(original.lines()) {
                return false;
            }
            let old_name = match p.key.as_str() {
                "youtube-3ggl-direct.json" => {
                    "githubassets → VLESS — YouTube без местных кэшей, кроме 3ggl (DNS и TCP)"
                }
                "all-except-ru-vless.json" => "Всё, кроме РФ → VLESS",
                _ => return true,
            };
            let mut template: Value = serde_json::from_str(original).expect("legacy profile");
            let saved = serde_json::from_str::<Value>(&p.json).ok();
            // The generated split template may differ in key order and indentation.
            if p.key == "all-except-ru-vless.json" && saved.as_ref() == Some(&template) {
                return false;
            }
            template["name"] = old_name.into();
            saved.as_ref() != Some(&template)
        });
    }

    pub(crate) fn unique_name(&self, base: &str, copy: bool) -> String {
        let used = |name: &str| {
            name.to_lowercase() == "встроенный профиль"
                || self
                    .profiles
                    .iter()
                    .any(|p| p.name.to_lowercase() == name.to_lowercase())
        };
        if !copy && !used(base) {
            return base.into();
        }
        let base = base
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once(" ("))
            .filter(|(_, n)| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            .map_or(base, |(s, _)| s);
        for i in 2.. {
            let suffix = format!(" ({i})");
            let mut name: String = base.chars().take(100 - suffix.len()).collect();
            name.push_str(&suffix);
            if !used(&name) {
                return name;
            }
        }
        unreachable!()
    }

    pub fn new_profile(&mut self) -> Result<String, String> {
        let mut value: Value =
            serde_json::from_str(include_str!("../../network/src/legacy-default.json"))
                .map_err(|e| e.to_string())?;
        value["name"] = self.unique_name("Новый профиль", false).into();
        self.save_profile(None, &value.to_string())
    }

    pub fn duplicate_profile(&mut self, key: &str) -> Result<String, String> {
        let src = self
            .profiles
            .iter()
            .find(|p| p.key == key)
            .ok_or("Профиль не найден")?;
        let value: Value = serde_json::from_str(&src.json).map_err(|e| e.to_string())?;
        self.copy_document(value)
    }

    pub fn copy_document(&mut self, mut value: Value) -> Result<String, String> {
        let name = value["name"].as_str().ok_or("Укажите имя")?;
        value["name"] = self.unique_name(name, true).into();
        self.store_snapshot(None, value)
    }

    pub fn rename_profile(&mut self, key: &str, name: &str) -> Result<(), String> {
        let src = self
            .profiles
            .iter()
            .find(|p| p.key == key)
            .ok_or("Профиль не найден")?;
        let mut value: Value = serde_json::from_str(&src.json).map_err(|e| e.to_string())?;
        value["name"] = name.into();
        self.store_snapshot(Some(key), value).map(|_| ())
    }

    pub fn save_profile(&mut self, key: Option<&str>, json: &str) -> Result<String, String> {
        v2dpi_windows_network::validate_profile_for_storage(json)?;
        self.store_snapshot(key, serde_json::from_str(json).map_err(|e| e.to_string())?)
    }

    fn store_snapshot(&mut self, key: Option<&str>, mut value: Value) -> Result<String, String> {
        let name = value["name"].as_str().unwrap_or("").trim().to_owned();
        if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
            return Err("Название профиля: от 1 до 100 символов".into());
        }
        let lower_name = name.to_lowercase();
        if lower_name == "встроенный профиль"
            || self.profiles.iter().any(|p| {
                !p.key.starts_with(v2dpi_update::catalog::MANAGED_PREFIX)
                    && Some(p.key.as_str()) != key
                    && p.name.to_lowercase() == lower_name
            })
        {
            return Err("Профиль с таким названием уже существует".into());
        }
        value["name"] = name.clone().into();
        let mut json = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
        if json.len() > 1_000_000 {
            json = value.to_string();
            if json.len() > 1_000_000 {
                return Err("Профиль больше 1 МБ".into());
            }
        }
        let id = match key {
            Some(key) => key.to_owned(),
            None => (1..)
                .map(|i| format!("profile-{i}"))
                .find(|key| !self.profiles.iter().any(|p| p.key == *key))
                .unwrap(),
        };
        let profile = Profile {
            key: id.clone(),
            name,
            json,
        };
        if key.is_some() {
            let dest = self
                .profiles
                .iter_mut()
                .find(|p| p.key == id)
                .ok_or("Профиль не найден")?;
            *dest = profile;
        } else {
            self.profiles.push(profile);
        }
        Ok(id)
    }

    pub fn remove_profile(&mut self, key: &str) -> Result<(), String> {
        if key == self.profile {
            return Err("Сначала выберите другой профиль".into());
        }
        let index = self
            .profiles
            .iter()
            .position(|p| p.key == key)
            .ok_or("Профиль не найден")?;
        self.profiles.remove(index);
        Ok(())
    }

    pub fn save(&self) -> io::Result<()> {
        let file = path()?;
        fs::create_dir_all(file.parent().unwrap())?;
        let temporary = file.with_extension("tmp");
        fs::write(&temporary, protect(&serde_json::to_vec(self)?, true)?)?;
        unsafe {
            if MoveFileExW(
                wide(&temporary).as_ptr(),
                wide(&file).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "V2DPI";

fn startup_command() -> Result<Vec<u16>, String> {
    let mut cmd = std::ffi::OsString::from("\"");
    cmd.push(env::current_exe().map_err(|e| e.to_string())?);
    cmd.push("\" --background");
    Ok(wide(cmd))
}

pub fn autostart() -> Result<bool, String> {
    let expected = startup_command()?;
    let key = wide(RUN_KEY);
    let name = wide(RUN_VALUE);
    let mut size = 0;
    unsafe {
        let err = RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size,
        );
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if err != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(err as i32).to_string());
        }
        if size == 0 || size > 65536 {
            return Ok(false);
        }
        let mut actual = vec![0u16; size as usize / 2];
        let err = RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            actual.as_mut_ptr().cast(),
            &mut size,
        );
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if err != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(err as i32).to_string());
        }
        actual.truncate(size as usize / 2);
        if actual == expected {
            return Ok(true);
        }
        // A direct MSI install can follow a portable client whose download timed out.
        let command = String::from_utf16_lossy(&actual);
        if is_portable_autostart(&command) && crate::machine::worker_for_client().is_ok() {
            set_autostart(true)?;
            return Ok(true);
        }
        Ok(false)
    }
}

fn is_portable_autostart(command: &str) -> bool {
    let Some(path) = command
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix("\" --background\0"))
    else {
        return false;
    };
    let path = std::path::Path::new(path);
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("V2DPI.exe"))
        && path.with_file_name("update-files.json").is_file()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let command = startup_command()?;
    let mut key = ptr::null_mut();
    unsafe {
        let err = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_SET_VALUE,
            ptr::null(),
            &mut key,
            ptr::null_mut(),
        );
        if err != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(err as i32).to_string());
        }
        let name = wide(RUN_VALUE);
        let err = if enabled {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        } else {
            RegDeleteValueW(key, name.as_ptr())
        };
        RegCloseKey(key);
        if err == ERROR_SUCCESS || (!enabled && err == ERROR_FILE_NOT_FOUND) {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(err as i32).to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serverless_route_survives_worker_ipc() {
        let settings = Settings::default();
        let data = serde_json::to_string(&settings.route().unwrap()).unwrap();
        assert!(matches!(
            serde_json::from_str::<v2dpi_windows_network::ServerRoute>(&data).unwrap(),
            v2dpi_windows_network::ServerRoute::WithoutServer
        ));
    }

    #[test]
    fn only_changes_to_the_active_server_route_require_a_switch() {
        let server = |name: &str| Server {
            name: name.into(),
            uri: format!("vless://test@{name}.example.com:443?security=tls"),
            subscription: None,
            priority: None,
        };
        for (profile, uses_server) in [("all-vless.json", true), ("direct-zapret.json", false)] {
            let empty = Settings {
                profile: profile.into(),
                profiles: vec![Profile {
                    key: profile.into(),
                    name: profile.into(),
                    json: v2dpi_windows_network::builtin_profile(profile).unwrap(),
                }],
                ..Settings::default()
            };
            let mut single = empty.clone();
            single.servers.push(server("first"));
            single.selected = Some(0);
            assert_eq!(single.uses_server(0), uses_server);
            assert_eq!(empty.server_route_changed(&single).unwrap(), uses_server);
            let mut more = single.clone();
            more.servers.insert(0, server("second"));
            more.selected = Some(1);
            assert!(!single.server_route_changed(&more).unwrap());

            let mut priority = more.clone();
            priority.cascade.enabled = true;
            assert_eq!(priority.uses_server(0), uses_server);
            assert_eq!(priority.uses_server(1), uses_server);
            assert_eq!(more.server_route_changed(&priority).unwrap(), uses_server);
            let mut reordered = priority.clone();
            reordered.servers[1].priority = Some(0);
            assert_eq!(
                priority.server_route_changed(&reordered).unwrap(),
                uses_server
            );
            assert_eq!(
                reordered.server_route_changed(&single).unwrap(),
                uses_server
            );
        }
    }

    #[test]
    fn foreign_sites_do_not_prevent_connecting_without_a_server() {
        let catalog = v2dpi_update::catalog::bundled();
        let mut settings = Settings::default();
        let entry = settings.built_in(&catalog).unwrap().entry;
        settings.profile = entry.key();
        settings.profiles.push(Profile {
            key: entry.key(),
            name: entry.name().into(),
            json: entry.document.to_string(),
        });
        assert!(settings.needs_vless().unwrap());
        assert!(matches!(
            settings.route().unwrap(),
            v2dpi_windows_network::ServerRoute::WithoutServer
        ));
    }

    #[test]
    fn only_selected_exits_require_servers() {
        use v2dpi_update::routes::{ForeignExit, Routes, WireGuardHop};
        use v2dpi_windows_network::{uses_exit, ServerRoute};
        let catalog = v2dpi_update::catalog::bundled();
        for (chatgpt, foreign, via, needs_vless, needs_proton) in [
            (None, ForeignExit::Vless, None, true, false),
            (
                Some(ForeignExit::Proton),
                ForeignExit::Vless,
                Some(WireGuardHop::Warp),
                true,
                true,
            ),
            (
                Some(ForeignExit::Proton),
                ForeignExit::Proton,
                Some(WireGuardHop::Warp),
                false,
                true,
            ),
            (
                Some(ForeignExit::Proton),
                ForeignExit::Proton,
                None,
                false,
                true,
            ),
        ] {
            let built = catalog
                .built_in(
                    "",
                    Some(Routes {
                        chatgpt,
                        foreign,
                        wireguard_via: via,
                        ..Default::default()
                    }),
                )
                .unwrap();
            let entry = built.entry;
            let json = entry.document.to_string();
            assert_eq!(uses_exit(&json, "wireguard").unwrap(), needs_proton);
            let mut settings = Settings {
                profile: entry.key(),
                routes: Some(built.routes),
                profiles: vec![Profile {
                    key: entry.key(),
                    name: entry.name().into(),
                    json,
                }],
                ..Default::default()
            };
            assert_eq!(settings.needs_vless().unwrap(), needs_vless);
            assert!(matches!(
                settings.route().unwrap(),
                ServerRoute::WithoutServer
            ));
            settings.servers.push(Server {
                name: "example".into(),
                uri: "vless://test@demo.example.com:443?security=tls".into(),
                subscription: None,
                priority: None,
            });
            settings.selected = Some(0);
            assert_eq!(
                matches!(settings.route().unwrap(), ServerRoute::Single(_)),
                needs_vless
            );
        }
    }

    #[test]
    #[ignore = "requires packaged Windows binaries; only validates generated configurations"]
    fn packaged_engines_accept_proton_routes() {
        use v2dpi_update::routes::{
            ForeignExit, RknExit, RknRoutes, Routes, Service, Telegram, TrafficRoute, WireGuardHop,
        };
        let package = PathBuf::from(std::env::var_os("V2DPI_PACKAGE_DIR").unwrap());
        let catalog = v2dpi_update::catalog::bundled();
        let base = Routes {
            chatgpt: Some(ForeignExit::Proton),
            foreign: ForeignExit::Proton,
            ..Default::default()
        };
        let all = Routes {
            youtube: Service::Proton,
            discord: Service::Proton,
            meta: Service::Proton,
            twitter: Service::Proton,
            telegram: Telegram::Proton,
            rkn: RknRoutes {
                with_zapret: Service::Proton,
                without_zapret: RknExit::Proton,
            },
            remaining: TrafficRoute::Proton,
            ..base.clone()
        };
        for routes in [
            Routes::default(),
            base.clone(),
            Routes {
                rkn: RknRoutes {
                    with_zapret: Service::Zapret,
                    without_zapret: RknExit::Proton,
                },
                ru: TrafficRoute::Proton,
                ..base.clone()
            },
            Routes {
                remaining: TrafficRoute::Proton,
                ..base.clone()
            },
            all.clone(),
            Routes {
                wireguard_via: Some(WireGuardHop::Warp),
                ..all.clone()
            },
        ] {
            let built = catalog.built_in("", Some(routes.clone())).unwrap();
            v2dpi_windows_network::check_profile(&built.entry.document.to_string(), &package)
                .unwrap_or_else(|e| panic!("{routes:?}: {e}"));
        }
    }

    #[test]
    fn legacy_snapshot_uses_the_built_in_name_without_replacing_installed_rules() {
        let catalog = v2dpi_update::catalog::bundled();
        for template in &catalog.profiles {
            let entry = catalog.built_in(&template.key(), None).unwrap().entry;
            let mut saved = entry.document.clone();
            saved["name"] = template.name().into();
            let mut profile = Profile {
                key: entry.key(),
                name: template.name().into(),
                json: saved.to_string(),
            };
            assert_eq!(profile.built_in_document(&entry).unwrap(), entry.document);
            saved["fastRetry"] = false.into();
            profile.json = saved.to_string();
            let exported = profile.built_in_document(&entry).unwrap();
            assert_eq!(exported["name"], "Встроенный профиль");
            assert_eq!(exported["fastRetry"], false);
            assert_ne!(exported, entry.document);
            let mut settings = Settings::default();
            let key = settings.copy_document(exported).unwrap();
            let copy = settings.profiles.iter().find(|p| p.key == key).unwrap();
            assert_eq!(copy.name, "Встроенный профиль (2)");
            assert_eq!(profile.name, template.name());
        }
    }

    #[test]
    fn configured_routes_survive_a_personal_selection_and_export_without_metadata() {
        use v2dpi_update::routes::{
            RknExit, RknRoutes, Routes, Service, TelegramFallback, TrafficRoute,
        };
        let catalog = v2dpi_update::catalog::bundled();
        let routes = Routes {
            ru: TrafficRoute::Warp,
            discord: Service::Warp,
            youtube: Service::Vless,
            telegram_fallback: TelegramFallback::Warp,
            rkn: RknRoutes {
                with_zapret: Service::Warp,
                without_zapret: RknExit::Vless,
            },
            ..Default::default()
        };
        let entry = catalog.built_in("", Some(routes.clone())).unwrap().entry;
        let mut settings = Settings {
            routes: Some(routes.clone()),
            profile: entry.key(),
            profiles: vec![Profile {
                key: entry.key(),
                name: entry.name().into(),
                json: entry.document.to_string(),
            }],
            ..Settings::default()
        };
        settings.profile = settings.copy_document(entry.document.clone()).unwrap();
        let restored = Settings::from_data(&serde_json::to_vec(&settings).unwrap()).unwrap();
        let built = restored.built_in(&catalog).unwrap();
        assert_eq!(built.routes, routes);
        assert_eq!(built.routes.telegram_fallback, TelegramFallback::Warp);
        assert_eq!(built.entry.document["telegramWsFallback"], "warp");
        assert_eq!(built.entry.document, entry.document);
        let mut copied: Value =
            serde_json::from_str(&restored.current_profile().unwrap().json).unwrap();
        assert_ne!(copied["name"], entry.name());
        copied["name"] = entry.name().into();
        assert_eq!(copied, entry.document);
    }

    #[test]
    fn restart_keeps_the_working_snapshot_after_a_downloaded_update_fails() {
        let mut catalog = v2dpi_update::catalog::bundled();
        let entry = &mut catalog.profiles[0];
        let working = entry.document.to_string();
        let settings = Settings {
            enabled: true,
            profile: entry.key(),
            profiles: vec![Profile {
                key: entry.key(),
                name: entry.name().into(),
                json: working.clone(),
            }],
            catalog_revision: catalog.revision,
            ..Settings::default()
        };
        // The signed file is installed before either validation or a live switch.
        catalog.revision += 1;
        entry.document["routing"]["final"] = "unsupported-route".into();
        let saved = serde_json::to_vec(&settings).unwrap();
        let mut restored = Settings::from_data(&saved).unwrap();
        assert!(!restored.adopt_installed_catalog(&catalog));
        assert_eq!(restored.current_profile().unwrap().json, working);
        assert!(restored.enabled);
    }

    #[test]
    fn upgrade_resumes_with_the_installed_recommendation_and_keeps_personal_copies() {
        let catalog = v2dpi_update::catalog::bundled();
        let entry = &catalog.profiles[0];
        for key in [entry.key(), "profile-1".into()] {
            // Legacy settings have no catalog revision.
            let data = serde_json::json!({
                "enabled": true, "port": 52042, "profile": key,
                "profiles": [
                    {"key": entry.key(), "name": "old", "json": "{}"},
                    {"key": "profile-1", "name": "personal", "json": "{}"}
                ]
            });
            let mut state = Settings::from_data(&serde_json::to_vec(&data).unwrap()).unwrap();
            assert!(state.adopt_installed_catalog(&catalog));
            let state_bytes = serde_json::to_vec(&state).unwrap();
            let mut state = Settings::from_data(&state_bytes).unwrap();
            assert!(!state.adopt_installed_catalog(&catalog));
            assert!(state.enabled);
            assert_eq!(state.port, 52042);
            assert_eq!(state.profile, key);
            assert_eq!(state.profiles[1].json, "{}");
            if key == entry.key() {
                assert_eq!(
                    state.current_profile().unwrap().json,
                    state.built_in(&catalog).unwrap().entry.document.to_string()
                );
            }
        }
    }

    #[test]
    fn retired_recommendation_preserves_the_selected_snapshot_and_personal_copies() {
        let retired = "recommended:githubassets-vless";
        let base = "recommended:youtube-3ggl-direct";
        for selected in [retired, base, "personal"] {
            let mut state = Settings {
                profile: selected.into(),
                profiles: [retired, base, "personal"]
                    .into_iter()
                    .map(|key| Profile {
                        key: key.into(),
                        name: key.into(),
                        json: "{}".into(),
                    })
                    .collect(),
                ..Settings::default()
            };
            state.migrate_catalog();
            state.migrate_catalog();
            assert_eq!(
                state.profile,
                if selected == retired { base } else { selected }
            );
            assert_eq!(state.current_profile().unwrap().name, selected);
            assert_eq!(state.profiles.len(), 2);
            assert!(state.profiles.iter().any(|p| p.key == "personal"));
        }
    }

    #[test]
    fn priority_order_survives_reload_and_disabled_mode_restores_manual_choice() {
        let mut settings = Settings::default();
        for name in ["one", "two", "three"] {
            settings.servers.push(Server {
                name: name.into(),
                uri: format!("vless://test@{name}.example.com:443?security=tls"),
                subscription: None,
                priority: None,
            });
        }
        settings.selected = Some(0);
        let mut legacy = serde_json::to_value(&settings).unwrap();
        legacy["cascade"] = serde_json::json!({"enabled":true, "servers":["obsolete"]});
        let mut loaded = Settings::from_data(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        loaded.servers.swap(1, 2);
        let route = loaded.route().unwrap().parse().unwrap();
        assert_eq!(route.first.host, "one.example.com");
        assert_eq!(route.reserves[0].host, "three.example.com");
        loaded.cascade.enabled = false;
        assert_eq!(
            loaded.route().unwrap().parse().unwrap().first.host,
            "one.example.com"
        );
    }

    fn damaged_settings() -> Vec<u8> {
        let mut invalid = protect(b"{}", true).unwrap();
        *invalid.last_mut().unwrap() ^= 1;
        assert_eq!(
            protect(&invalid, false).unwrap_err().raw_os_error(),
            Some(ERROR_INVALID_DATA as i32)
        );
        invalid
    }

    #[test]
    fn invalid_dpapi_data_can_be_kept_or_backed_up_before_a_fresh_start() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.dat");
        let backup = dir.path().join("settings.dat.bak");
        let invalid = damaged_settings();
        fs::write(&file, &invalid).unwrap();

        assert!(Settings::load_from(&file, |_| false).unwrap().is_none());
        assert_eq!(fs::read(&file).unwrap(), invalid);
        assert!(!backup.exists());

        fs::write(&backup, b"older backup").unwrap();
        let next = dir.path().join("settings.dat.1.bak");
        let fresh = Settings::load_from(&file, |path| path == next)
            .unwrap()
            .unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"older backup");
        assert_eq!(fs::read(&next).unwrap(), invalid);
        assert!(!file.exists());
        assert!(!fresh.enabled);
        assert!(fresh.servers.is_empty());
        assert!(fresh.current_profile().is_some());
        let restart = Settings::load_from(&file, |_| panic!()).unwrap().unwrap();
        assert_eq!(restart.profile, fresh.profile);
    }

    #[test]
    fn reset_never_overwrites_a_new_backup_or_moves_changed_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.dat");
        let invalid = damaged_settings();
        fs::write(&file, &invalid).unwrap();
        assert!(Settings::load_from(&file, |backup| {
            fs::write(backup, b"another backup").unwrap();
            true
        })
        .is_err());
        assert_eq!(fs::read(&file).unwrap(), invalid);
        assert_eq!(
            fs::read(file.with_extension("dat.bak")).unwrap(),
            b"another backup"
        );
        let valid = protect(br#"{"port":52042}"#, true).unwrap();
        assert!(Settings::load_from(&file, |_| {
            fs::write(&file, &valid).unwrap();
            true
        })
        .is_err());
        assert_eq!(
            Settings::load_from(&file, |_| panic!())
                .unwrap()
                .unwrap()
                .port,
            52042
        );
    }

    #[test]
    fn settings_read_and_json_errors_do_not_offer_a_reset() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Settings::load_from(dir.path(), |_| panic!()).is_err());
        let file = dir.path().join("settings.dat");
        let data = protect(b"not json", true).unwrap();
        fs::write(&file, &data).unwrap();
        assert!(Settings::load_from(&file, |_| panic!()).is_err());
        assert_eq!(fs::read(&file).unwrap(), data);
    }

    #[test]
    fn private_settings_round_trip_through_current_user_dpapi() {
        let data = br#"{"servers":[{"name":"test","uri":"vless://test-only"}]}"#;
        let encrypted = protect(data, true).unwrap();
        assert!(!encrypted.windows(8).any(|w| w == b"vless://"));
        assert_eq!(protect(&encrypted, false).unwrap(), data);
    }

    #[test]
    fn legacy_filename_keeps_the_selected_policy_without_seeding_the_catalog() {
        let data = br#"{"servers":[{"name":"test","uri":"vless://fixture"}],"selected":0,"profile":"youtube-vless.json"}"#;
        let settings = Settings::from_data(data).unwrap();
        assert_eq!(settings.selected, Some(0));
        assert_eq!(settings.servers[0].name, "test");
        assert_eq!(
            settings.current_profile().unwrap().name,
            "githubassets → VLESS — YouTube VLESS"
        );
        assert_eq!(settings.profiles.len(), 1);
    }

    #[test]
    fn split_template_migration_ignores_formatting_but_keeps_user_changes() {
        let key = "all-except-ru-vless.json";
        let mut settings = Settings {
            profile: key.into(),
            ..Settings::default()
        };
        settings.migrate_catalog();
        let mut doc: Value =
            serde_json::from_str(&settings.current_profile().unwrap().json).unwrap();
        settings.profile.clear();
        let mut snapshot = settings.profiles[0].clone();
        settings.profiles[0].json = doc.to_string();
        settings.migrate_catalog();
        assert!(settings.profiles.is_empty());

        doc["fastRetry"] = false.into();
        snapshot.json = doc.to_string();
        settings.profiles.push(snapshot);
        settings.migrate_catalog();
        assert_eq!(settings.profiles.len(), 1);
    }

    #[test]
    fn new_install_starts_without_a_profile() {
        let settings = Settings::from_data(b"{}").unwrap();
        assert!(settings.profiles.is_empty());
        assert!(settings.current_profile().is_none());
        assert!(!settings.enabled);
    }

    #[test]
    fn loading_legacy_duplicates_preserves_the_selected_endpoint_and_manual_name() {
        let data = br#"{"servers":[
            {"name":"Independent","uri":"vless://test@one.example.com:443?security=tls"},
            {"name":"Feed","uri":"vless://test@two.example.com:443?security=tls#feed","subscription":"https://example.com/list"},
            {"name":"Personal","uri":"vless://test@two.example.com:443?security=tls#home"}
        ],"selected":2}"#;
        let settings = Settings::from_data(data).unwrap();
        assert_eq!(settings.servers.len(), 2);
        assert_eq!(settings.selected, Some(1));
        assert_eq!(settings.servers[1].name, "Personal");
        assert!(settings.servers[1].subscription.is_none());
    }

    #[test]
    fn profile_copies_are_independent_and_survive_restart() {
        let mut settings = Settings::default();
        let original = settings.new_profile().unwrap();
        settings.profile.clone_from(&original);
        let id = settings.duplicate_profile(&original).unwrap();
        let mut value: Value =
            serde_json::from_str(&settings.profiles.last().unwrap().json).unwrap();
        assert_eq!(value["name"], "Новый профиль (2)");
        value["name"] = "Для работы".into();
        value["fastRetry"] = true.into();
        settings
            .save_profile(Some(&id), &value.to_string())
            .unwrap();
        assert_eq!(settings.current_profile().unwrap().name, "Новый профиль");
        assert!(settings.save_profile(None, &value.to_string()).is_err());
        assert!(settings.remove_profile(&original).is_err());
        settings.profile = id;
        settings.port = 49163;
        settings.enabled = true;
        let restored = Settings::from_data(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(restored.current_profile().unwrap().name, "Для работы");
        assert_eq!(restored.port, 49163);
        assert!(restored.enabled);
        assert_eq!(
            serde_json::from_str::<Value>(&restored.current_profile().unwrap().json).unwrap(),
            value
        );
    }

    #[test]
    fn startup_command_quotes_the_application_and_requests_background_mode() {
        let command = startup_command().unwrap();
        let text = String::from_utf16(&command[..command.len() - 1]).unwrap();
        assert!(text.starts_with('"'));
        assert!(text.ends_with("\" --background"));
    }

    #[test]
    fn catalog_snapshots_can_be_copied_and_renamed_independently_of_engine_support() {
        let mut settings = Settings::default();
        let json = v2dpi_windows_network::builtin_profile("youtube-3ggl-direct.json").unwrap();
        let key = settings.save_profile(None, &json).unwrap();
        let copy = settings.duplicate_profile(&key).unwrap();
        settings.rename_profile(&copy, "Копия 3ggl").unwrap();
        let p = settings.profiles.iter().find(|p| p.key == copy).unwrap();
        let value: Value = serde_json::from_str(&p.json).unwrap();
        assert_eq!(value["name"], p.name);
        assert_eq!(value["youtubeStartupRetry"], true);
        settings.remove_profile(&copy).unwrap();
        assert_eq!(settings.profiles.len(), 1);
    }
}
