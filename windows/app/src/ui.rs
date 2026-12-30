mod desktop;
mod diagnostics;
mod finder;
mod flags;
mod tray;

use super::{
    model::{CatalogRequest, Model, Probe},
    settings::Settings,
    update::Updater,
    wide,
};
use std::cell::RefCell;
use tray::{Choice, Event, Tray};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
};

pub fn confirm_warp() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO,
    };
    unsafe {
        MessageBoxW(std::ptr::null_mut(),
            wide("V2DPI зарегистрирует устройство в Cloudflare. Принять условия WARP и подключиться?\nhttps://www.cloudflare.com/application/terms/").as_ptr(),
            wide("Cloudflare WARP").as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
    }
}

fn confirm_settings_reset(backup: &std::path::Path) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO,
    };
    let message = format!(
        "Windows не может расшифровать настройки. Возможно, файл повреждён или создан в другой учётной записи.\n\n\
         Запустить V2DPI с настройками по умолчанию? Серверы и личные профили придётся добавить заново.\n\n\
         Исходный файл сохранится в\n{}",
        backup.display()
    );
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("V2DPI").as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

pub fn show_error(hwnd: HWND, message: &str) {
    unsafe {
        MessageBoxW(
            hwnd,
            wide(message).as_ptr(),
            wide("V2DPI").as_ptr(),
            MB_ICONERROR | MB_OK,
        );
    }
}
// The Win32 menu runs a nested message loop on the tray thread. Never
// borrow the model across TrackPopupMenuEx or re-enter an in-flight action.
thread_local! {
    static ACTIVE: RefCell<Option<Desktop>> = const { RefCell::new(None) };
}

fn with_ui<T>(action: impl FnOnce(&mut Desktop) -> T) -> Option<T> {
    ACTIVE.with(|app| app.try_borrow_mut().ok()?.as_mut().map(action))
}

pub fn run(background: bool) -> Result<(), String> {
    let Some(_singleton) = tray::singleton(background)? else {
        return Ok(());
    };
    let mut reset = false;
    let Some(settings) = Settings::load(|backup| {
        reset = confirm_settings_reset(backup);
        reset
    })
    .map_err(|e| format!("Не удалось прочитать настройки. {e}"))?
    else {
        return Ok(());
    };
    let mut app = Desktop {
        model: Model::new(settings)?,
        history: diagnostics::History::default(),
        finder: finder::Finder::default(),
        updater: Updater::default(),
        tray: Tray::new()?,
        management: None,
        window_error: None,
        exiting: false,
    };
    app.model.resume();
    if reset || !app.model.settings.hide_on_startup {
        app.open(false);
    }
    ACTIVE.set(Some(app));
    let result = tray::run();
    ACTIVE.take();
    result
}

struct Desktop {
    history: diagnostics::History,
    model: Model,
    finder: finder::Finder,
    updater: Updater,
    tray: Tray,
    management: Option<desktop::Management>,
    window_error: Option<String>,
    exiting: bool,
}

impl Desktop {
    fn active_reserve_index(&self) -> Option<usize> {
        self.model
            .priority_index
            .filter(|_| self.model.enabled)
            .and_then(|rank| self.model.settings.priority_indices().get(rank).copied())
    }

    fn reserve_status(&self) -> String {
        if !self.model.enabled {
            return "Автоматическое переключение включено".into();
        }
        let settings = &self.model.settings;
        self.active_reserve_index()
            .map(|i| format!("Активен: {}", settings.servers[i].name))
            .unwrap_or_else(|| "Ожидание доступного сервера".into())
    }

    fn open(&mut self, navigate_to_servers: bool) {
        if self.exiting {
            return;
        }
        self.updater.check();
        self.window_error = self
            .show_desktop(navigate_to_servers)
            .err()
            .map(|error| format!("Не удалось открыть окно V2DPI. {error}"));
    }

    fn poll(&mut self) {
        while let Ok(event) = self.tray.events.try_recv() {
            match event {
                Event::Select(Choice::Manage) => self.open(false),
                Event::Select(Choice::Toggle) => self.model.toggle(),
                Event::Select(Choice::Update) => {
                    if !self.updater.working() {
                        self.updater.download();
                        self.open(false);
                    }
                }
                Event::Select(Choice::Paste) => {
                    self.open(true);
                    self.model.notice = arboard::Clipboard::new()
                        .and_then(|mut c| c.get_text())
                        .map_err(|e| e.to_string())
                        .and_then(|s| self.model.import_subscription(&s))
                        .err();
                }
                Event::Select(Choice::Automatic) => {
                    if !self.model.settings.cascade.enabled {
                        self.model.notice = self.model.set_auto_switch(true).err();
                    }
                }
                Event::Select(Choice::Server(uri)) => {
                    if let Some(i) = self
                        .model
                        .settings
                        .servers
                        .iter()
                        .position(|s| s.uri == uri)
                    {
                        self.model.choose_server(i);
                    }
                }
                Event::Select(Choice::Profile(key)) => self.model.choose_profile(&key),
                Event::MenuError(message) => self.model.notice = Some(message),
                Event::Exit | Event::Select(Choice::Quit) => self.exit(),
            }
        }
        self.poll_desktop();
        self.finder.poll();
        self.model.poll();
        self.history.observe(&self.model);
        match self.updater.poll() {
            crate::update::UpdateEffect::RestartApp => self.exit(),
            crate::update::UpdateEffect::ReloadDesktop => {
                if self.management.take().is_some() {
                    self.open(false);
                }
            }
            crate::update::UpdateEffect::None => (),
        }
        if self.exiting && self.model.can_exit() && !self.updater.working() {
            self.tray.quit();
        }
    }

    fn exit(&mut self) {
        self.management = None;
        self.finder.stop();
        self.exiting = true;
        self.updater.shutdown();
        self.model.shutdown();
    }
}
