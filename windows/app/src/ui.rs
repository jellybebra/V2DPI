mod chrome;
mod finder;
mod flags;
mod managers;
mod tray;
mod widgets;

use super::{
    model::{Model, Probe},
    update::Updater,
    wide,
};
use crate::settings::AppTheme;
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

impl AppTheme {
    fn preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Light => ThemePreference::Light,
            Self::Dark => ThemePreference::Dark,
        }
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
    let Some(_singleton) = tray::singleton()? else {
        return Ok(());
    };
    let model = Model::load()?;
    let mut viewport = ViewportBuilder::default()
        .with_title("V2DPI")
        .with_inner_size([300., 268.])
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_active(!background)
        .with_taskbar(false)
        .with_window_level(WindowLevel::AlwaysOnTop);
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
            setup(
                &cc.egui_ctx,
                &model.settings.light_preset,
                &model.settings.dark_preset,
            );
            cc.egui_ctx.set_theme(model.settings.theme.preference());
            let RawWindowHandle::Win32(raw) = cc.window_handle()?.as_raw() else {
                return Err("Требуется рабочий стол Windows".into());
            };
            let tray = Tray::new(raw.hwnd.get() as HWND, cc.egui_ctx.clone())?;
            cc.egui_ctx.set_embed_viewports(false);
            let app = Rc::new(RefCell::new(Desktop::new(model, tray, background)));
            ACTIVE.with_borrow_mut(|slot| *slot = Rc::downgrade(&app));
            Ok(Box::new(WindowsApp(app)))
        }),
    )
    .map_err(|e| e.to_string())
}

#[derive(Copy, Clone, Eq, PartialEq, Hash)]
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
struct Editor {
    key: String,
    name: String,
    json: String,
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
    model: Model,
    finder: finder::Finder,
    updater: Updater,
    tray: Tray,
    page: Option<Manager>,
    port: String,
    autostart: bool,
    form: Option<ServerForm>,
    editor: Option<Editor>,
    prompt: Option<Prompt>,
    priority_draft: Option<Vec<PriorityServer>>,
    error: Option<(Manager, String)>,
    resumed: bool,
    background: bool,
    exiting: bool,
    last_panel_size: Vec2,
}
impl Desktop {
    fn new(model: Model, tray: Tray, background: bool) -> Self {
        let port = model.settings.port.to_string();
        let autostart = model.autostart();
        Self {
            finder: finder::Finder::new(model.settings.finder.clone()),
            model,
            updater: Updater::default(),
            tray,
            page: None,
            port,
            autostart,
            form: None,
            editor: None,
            prompt: None,
            priority_draft: None,
            error: None,
            resumed: false,
            background,
            exiting: false,
            last_panel_size: Vec2::ZERO,
        }
    }
    fn hwnd(&self) -> isize {
        self.tray.hwnd as isize
    }
    fn open(&mut self, ctx: &Context, m: Manager) {
        self.tray.hide();
        self.select_page(m);
        ctx.send_viewport_cmd_to(Manager::window_id(), ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn paste_subscription(&mut self, ctx: &Context) {
        let (focus, modal) = ctx.memory(|m| (m.focused(), m.top_modal_layer()));
        if modal.is_some()
            || Popup::is_any_open(ctx)
            || focus.is_some_and(|id| TextEdit::load_state(ctx, id).is_some())
            || (self.page == Some(Manager::Servers) && self.form.is_some())
            || (self.page == Some(Manager::Profiles) && self.editor.is_some())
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
                self.open(ctx, Manager::Servers);
            } else {
                self.select_page(Manager::Servers);
            }
            self.error = self
                .model
                .import_subscription(&text)
                .err()
                .map(|message| (Manager::Servers, message));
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
        self.page = Some(page);
    }
    fn poll(&mut self) {
        self.finder.poll();
        self.model.poll();
        if self.updater.poll() {
            self.exit();
            // A secondary viewport can hide the root HWND via ShowWindow. Wake
            // the actual Win32 window so eframe finishes shutdown after the worker.
            self.page = None;
            self.tray.open();
        }
    }

    fn exit(&mut self) {
        self.finder.stop();
        self.exiting = true;
        self.updater.shutdown();
        self.model.shutdown();
    }
    fn panel(&mut self, ctx: &Context) {
        let style = ctx.style();
        let ink = style.visuals.text_color();
        let dark = style.visuals.dark_mode;
        let material = style
            .visuals
            .window_fill
            .lerp_to_gamma(ink, if dark { 0.30 } else { 0.065 });
        let panel = Frame::new()
            .inner_margin(12.)
            .corner_radius(11.)
            .fill(material)
            .stroke(Stroke::new(1., material.lerp_to_gamma(ink, 0.24)));
        CentralPanel::default().frame(panel).show(ctx, |ui| {
            let frame_color = |amount| material.lerp_to_gamma(ink, amount);
            let visuals = ui.visuals_mut();
            visuals.weak_text_color = Some(frame_color(0.82));
            visuals.widgets.noninteractive.bg_stroke = Stroke::new(1., frame_color(0.22));
            for (widget, strength) in [
                (&mut visuals.widgets.inactive, 0.22),
                (&mut visuals.widgets.hovered, 0.30),
                (&mut visuals.widgets.active, 0.34),
            ] {
                widget.weak_bg_fill = if dark {
                    frame_color(strength)
                } else {
                    Color32::WHITE.lerp_to_gamma(material, 0.22)
                };
                widget.bg_stroke = Stroke::new(1., frame_color(0.28));
            }
            let content = ScrollArea::vertical()
                .id_salt("tray-content")
                .auto_shrink([false, true])
                .show(ui, |ui| self.panel_contents(ctx, ui));
            let height = content.content_size.y + panel.total_margin().sum().y;
            let size = (vec2(300., height) * ctx.pixels_per_point()).ceil();
            if size != self.last_panel_size {
                self.last_panel_size = size;
                self.tray.position(size);
                ctx.request_repaint();
            }
        });
    }

    fn panel_contents(&mut self, ctx: &Context, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(6., 0.);
        ui.horizontal(|ui| {
            ui.label(strong("V2DPI", 14.));
            ui.label(RichText::new(crate::update::VERSION).size(11.).weak());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.model.enabled;
                ui.add_enabled_ui(!self.model.show_busy(), |ui| {
                    lock_during_switch(ui, self.model.busy);
                    if switch(
                        ui,
                        enabled,
                        if enabled {
                            "Выключить прокси"
                        } else {
                            "Включить прокси"
                        },
                    )
                    .clicked()
                    {
                        self.model.toggle(self.hwnd());
                    }
                });
                if self.model.show_busy() {
                    ui.add(Spinner::new().size(14.));
                }
            });
        });
        {
            ui.add_space(10.);
            selection_caption(ui, "Профиль", self.model.switching_profile());
            ui.add_space(4.);
            ui.add_enabled_ui(!self.model.show_busy(), |ui| {
                lock_during_switch(ui, self.model.busy);
                let selected = self
                    .model
                    .settings
                    .current_profile()
                    .map_or("Выбрать профиль", |p| p.name.as_str())
                    .to_owned();
                let picker = selection_button(ui, "Профиль", &selected);
                if picker.clicked() {
                    let items = self
                        .model
                        .profile_choices()
                        .into_iter()
                        .map(|(key, name)| (Choice::Profile(key), name))
                        .collect();
                    if let Err(err) = self.tray.show_choices(
                        picker.rect,
                        ctx.pixels_per_point(),
                        items,
                        Some(Choice::Profile(self.model.settings.profile.clone())),
                    ) {
                        self.model.notice = Some(err.to_string());
                    }
                }
                picker.on_hover_text(selected);
            });
        }
        ui.add_space(10.);
        selection_caption(ui, "Сервер", self.model.switching_server());
        ui.add_space(4.);
        let settings = &self.model.settings;
        let server = settings
            .selected
            .and_then(|index| settings.servers.get(index));
        let name = if settings.cascade.enabled {
            "Автовыбор"
        } else {
            server.map_or("Нет серверов", |s| s.name.as_str())
        };
        let picker = ui
            .add_enabled_ui(
                !self.model.show_busy() && !settings.servers.is_empty(),
                |ui| {
                    lock_during_switch(ui, self.model.busy);
                    selection_button(ui, "Сервер", name)
                },
            )
            .inner;
        if picker.clicked() {
            let selected = if settings.cascade.enabled {
                Some(Choice::Automatic)
            } else {
                server.map(|s| Choice::Server(s.uri.clone()))
            };
            let mut items = vec![(Choice::Automatic, "Автовыбор".to_owned())];
            for (i, s) in settings.servers.iter().enumerate() {
                let label = match self.model.probe(i) {
                    Probe::Success(ms) => format!("{} · {ms} мс", s.name),
                    Probe::Failure(_) => format!("{} · Ошибка", s.name),
                    Probe::Checking => format!("{} · Проверка…", s.name),
                    Probe::None => s.name.clone(),
                };
                items.push((Choice::Server(s.uri.clone()), label));
            }
            if let Err(e) =
                self.tray
                    .show_choices(picker.rect, ctx.pixels_per_point(), items, selected)
            {
                self.model.notice = Some(e.to_string());
            }
        }
        if settings.cascade.enabled {
            picker.on_hover_text(self.reserve_status());
        }
        if self.updater.download_failed {
            ui.add_space(8.);
            ui.add(
                Label::new(
                    RichText::new(&self.updater.status)
                        .small()
                        .color(ui.visuals().error_fg_color),
                )
                .wrap(),
            );
        }
        if let Some(msg) = &self.model.notice {
            ui.add_space(8.);
            ui.add(
                Label::new(RichText::new(msg).small().weak())
                    .selectable(true)
                    .wrap(),
            );
            if *msg == crate::machine::install_notice() {
                if ui
                    .add_enabled(
                        !self.updater.working(),
                        Button::new("Скачать сетевой компонент…"),
                    )
                    .clicked()
                {
                    if let Some(dest) = rfd::FileDialog::new()
                        .set_file_name(v2dpi_update::WORKER_INSTALLER)
                        .add_filter("Windows Installer", &["msi"])
                        .save_file()
                    {
                        self.updater.save_worker(dest);
                    }
                }
                if let Some(status) = &self.updater.worker_status {
                    ui.small(status);
                }
            }
        }
        ui.add_space(10.);
        separator(ui);
        ui.add_space(5.);
        Frame::new()
            .outer_margin(Margin::symmetric(-6, 0))
            .show(ui, |ui| {
                if menu_row(ui, "Открыть V2DPI").clicked() {
                    self.open(ctx, self.page.unwrap_or(Manager::Servers));
                }
                if let Some(version) = self.updater.available() {
                    let caption = if self.updater.downloading {
                        format!("Загрузка {version}…")
                    } else {
                        format!("Обновить до {version}")
                    };
                    if ui
                        .add_enabled_ui(!self.updater.working(), |ui| menu_row(ui, &caption))
                        .inner
                        .clicked()
                    {
                        self.updater.download();
                    }
                }
                if menu_row(ui, "Выйти").clicked() {
                    self.exit();
                }
            });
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
            self.model.resume(self.hwnd());
            if self.background {
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        }
        while let Ok(event) = self.tray.events.try_recv() {
            match event {
                Event::Open => {
                    self.last_panel_size = Vec2::ZERO;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                }
                Event::Hide => self.tray.hide(),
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
                Event::Select(Choice::Profile(key)) => self.model.choose_profile(&key, self.hwnd()),
                Event::MenuError(message) => self.model.notice = Some(message),
                Event::Exit => self.exit(),
            }
        }
        self.poll();
        if self.exiting && self.model.can_exit() && !self.updater.working() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.tray.hide();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Comma)) {
            self.open(ctx, Manager::Settings);
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) && !Popup::is_any_open(ctx) {
            self.tray.hide();
        }
        self.paste_subscription(ctx);
        self.panel(ctx);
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
