mod desktop;
mod diagnostics;
mod finder;
mod flags;
mod managers;
mod tray;
mod widgets;

use super::{
    model::{CatalogRequest, Model, Probe},
    update::Updater,
    wide,
};
use eframe::egui::{self, *};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    time::Duration,
};
use tray::{Choice, Event, Tray};
use widgets::*;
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
// Each native viewport receives input and repaints independently, even when
// Explorer has hidden the tray panel. Winit dispatches them on this UI thread.
thread_local! {static ACTIVE: RefCell<Weak<RefCell<Desktop>>> = const {RefCell::new(Weak::new())};}
fn with_ui(action: impl FnOnce(&mut Desktop)) {
    ACTIVE.with_borrow(|slot| {
        if let Some(app) = slot.upgrade() {
            if let Ok(mut state) = app.try_borrow_mut() {
                action(&mut state);
            }
        }
    });
}
struct WindowsApp(Rc<RefCell<Desktop>>);

pub fn run(background: bool) -> Result<(), String> {
    let Some(_singleton) = tray::singleton(background)? else {
        return Ok(());
    };
    let model = Model::load()?;
    let mut viewport = ViewportBuilder::default()
        .with_title("V2DPI")
        .with_inner_size([1., 1.])
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_active(false)
        .with_visible(false)
        .with_taskbar(false);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../app-128.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "V2DPI",
        options,
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            cc.egui_ctx
                .set_theme(theme_preference(model.settings.theme));
            let RawWindowHandle::Win32(raw) = cc.window_handle()?.as_raw() else {
                return Err("Требуется рабочий стол Windows".into());
            };
            let tray = Tray::new(raw.hwnd.get() as HWND, cc.egui_ctx.clone())?;
            cc.egui_ctx.set_embed_viewports(false);
            let app = Rc::new(RefCell::new(Desktop::new(model, tray)));
            ACTIVE.with_borrow_mut(|slot| *slot = Rc::downgrade(&app));
            Ok(Box::new(WindowsApp(app)))
        }),
    )
    .map_err(|e| e.to_string())
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Manager {
    Finder,
    Servers,
    Profiles,
    Settings,
}
impl Manager {
    fn title(self) -> &'static str {
        match self {
            Self::Finder => "Параметры поиска",
            Self::Servers => "Серверы",
            Self::Profiles => "Профили",
            Self::Settings => "Настройки",
        }
    }
    fn window_id() -> ViewportId {
        ViewportId::from_hash_of("management")
    }
}
#[derive(Default)]
struct ServerForm {
    index: Option<usize>,
    name: String,
    link: String,
}
#[derive(Default)]
struct ProfileImport {
    target: Option<(String, String)>,
    document: Option<serde_json::Value>,
    error: Option<String>,
}
enum Prompt {
    Server(usize, String),
    Profile(String, String),
    Rename(String, String),
}
struct PriorityServer {
    uri: String,
    name: String,
    subscription_host: String,
}
struct Desktop {
    history: diagnostics::History,
    model: Model,
    finder: finder::Finder,
    updater: Updater,
    tray: Tray,
    management: Option<desktop::Management>,
    page: Option<Manager>,
    port: String,
    autostart: bool,
    form: Option<ServerForm>,
    profile_import: Option<ProfileImport>,
    prompt: Option<Prompt>,
    priority_draft: Option<Vec<PriorityServer>>,
    error: Option<(Manager, String)>,
    resumed: bool,
    exiting: bool,
}
impl Desktop {
    fn new(model: Model, tray: Tray) -> Self {
        let port = model.settings.port.to_string();
        let autostart = model.autostart();
        Self {
            history: diagnostics::History::default(),
            finder: finder::Finder::new(model.settings.finder.clone()),
            model,
            updater: Updater::default(),
            tray,
            management: None,
            page: None,
            port,
            autostart,
            form: None,
            profile_import: None,
            prompt: None,
            priority_draft: None,
            error: None,
            resumed: false,
            exiting: false,
        }
    }
    fn hwnd(&self) -> isize {
        self.tray.hwnd as isize
    }
    fn open(&mut self, ctx: &Context, destination: Option<Manager>) {
        self.updater.check();
        self.tray.hide();
        let page = destination.or(self.page).unwrap_or(Manager::Servers);
        match self.show_desktop(ctx, page, destination.is_some()) {
            Ok(()) => return,
            Err(error) => {
                self.model.notice = Some(format!("Не удалось открыть окно управления. {error}"))
            }
        }
        self.open_native(ctx, page);
    }
    fn open_native(&mut self, ctx: &Context, m: Manager) {
        self.select_page(m);
        ctx.send_viewport_cmd_to(Manager::window_id(), ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(Manager::window_id(), ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn paste_subscription(&mut self, ctx: &Context) {
        let (focus, modal) = ctx.memory(|m| (m.focused(), m.top_modal_layer()));
        if modal.is_some()
            || Popup::is_any_open(ctx)
            || focus.is_some_and(|id| TextEdit::load_state(ctx, id).is_some())
            || (self.page == Some(Manager::Servers) && self.form.is_some())
            || (self.page == Some(Manager::Profiles) && self.profile_import.is_some())
        {
            return;
        }
        let pasted = ctx.input_mut(|i| {
            let at = i
                .events
                .iter()
                .position(|e| matches!(e, egui::Event::Paste(_)))?;
            match i.events.remove(at) {
                egui::Event::Paste(text) => Some(text),
                _ => None,
            }
        });
        if let Some(text) = pasted {
            if ctx.viewport_id() == ViewportId::ROOT {
                self.open(ctx, Some(Manager::Servers));
            } else {
                self.select_page(Manager::Servers);
            }
            let error = self.model.import_subscription(&text).err();
            if self.management.is_some() {
                self.model.notice = error.clone();
            }
            self.error = error.map(|message| (Manager::Servers, message));
        }
    }

    fn select_page(&mut self, page: Manager) {
        if self.page == Some(page) {
            return;
        }
        if page == Manager::Settings {
            self.port = self.model.settings.port.to_string();
            self.autostart = self.model.autostart();
        }
        if page == Manager::Profiles {
            self.model.request_catalog(CatalogRequest::Check);
        }
        self.page = Some(page);
    }
    fn poll(&mut self, ctx: &Context) {
        while let Ok(event) = self.tray.events.try_recv() {
            match event {
                Event::Select(Choice::Manage) => self.open(ctx, None),
                Event::Select(Choice::Toggle) => self.model.toggle(),
                Event::Select(Choice::Update) => {
                    if !self.updater.working() {
                        self.updater.download();
                        self.open(ctx, None);
                    }
                }
                Event::Select(Choice::Paste) => {
                    self.open(ctx, Some(Manager::Servers));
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
                        self.model.choose_server(i, self.hwnd());
                    }
                }
                Event::Select(Choice::Profile(key)) => self.model.choose_profile(&key),
                Event::MenuError(message) => self.model.notice = Some(message),
                Event::Exit | Event::Select(Choice::Quit) => self.exit(),
            }
        }
        self.poll_desktop(ctx);
        self.finder.poll();
        self.model.poll();
        self.history.observe(&self.model);
        match self.updater.poll() {
            crate::update::UpdateEffect::RestartApp => {
                self.exit();
                self.page = None;
            }
            crate::update::UpdateEffect::ReloadDesktop => {
                if let Some(window) = self.management.take() {
                    let page = window.initial_page;
                    drop(window);
                    if let Err(error) = self.show_desktop(ctx, page, false) {
                        self.model.notice =
                            Some(format!("Не удалось открыть окно управления. {error}"));
                        self.open_native(ctx, page);
                    }
                }
            }
            crate::update::UpdateEffect::None => (),
        }
        if self.exiting && self.model.can_exit() && !self.updater.working() {
            // eframe processes the final close on a root frame, including after a tray-only session.
            self.tray.wake_for_exit();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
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

impl eframe::App for WindowsApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Ok(mut state) = self.0.try_borrow_mut() {
            state.root(ctx);
        }
    }
}
impl Desktop {
    fn root(&mut self, ctx: &Context) {
        if !self.resumed {
            self.resumed = true;
            self.model.resume();
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            if !self.model.settings.hide_on_startup {
                self.open(ctx, Some(Manager::Servers));
            }
        }
        self.poll(ctx);
        if self.exiting && self.model.can_exit() && !self.updater.working() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.tray.hide();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Comma)) {
            self.open(ctx, Some(Manager::Settings));
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) && !Popup::is_any_open(ctx) {
            self.tray.hide();
        }
        self.paste_subscription(ctx);
        if self.page.is_some() {
            self.manager_window(ctx);
        }

        ctx.request_repaint_after(if self.model.busy || self.model.checking || self.exiting {
            Duration::from_millis(90)
        } else {
            Duration::from_millis(500)
        });
    }
}

fn theme_preference(theme: crate::settings::AppTheme) -> ThemePreference {
    match theme {
        crate::settings::AppTheme::Light => ThemePreference::Light,
        crate::settings::AppTheme::Dark => ThemePreference::Dark,
        crate::settings::AppTheme::System => ThemePreference::System,
    }
}
