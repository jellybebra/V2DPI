mod finder;
mod managers;
mod tray;
mod widgets;

use super::{
    model::{Model, Probe},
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
use tray::{Event, Tray};
use widgets::*;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
};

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
    if let Ok(icon) =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../resources/icons/128x128.png"))
    {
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
    Reserve,
    Servers,
    Profiles,
    Settings,
}
impl Manager {
    fn title(self) -> &'static str {
        match self {
            Self::Finder => "Поиск серверов REALITY",
            Self::Reserve => "Автоматическое переключение",
            Self::Servers => "VLESS-серверы",
            Self::Profiles => "Профили",
            Self::Settings => "Настройки",
        }
    }
    fn id(self) -> ViewportId {
        ViewportId::from_hash_of(self)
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
struct Desktop {
    model: Model,
    finder: finder::Finder,
    updater: Updater,
    tray: Tray,
    reserve: Option<crate::settings::Cascade>,
    servers: bool,
    profiles: bool,
    settings: bool,
    port: String,
    autostart: bool,
    form: Option<ServerForm>,
    editor: Option<Editor>,
    prompt: Option<Prompt>,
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
            reserve: None,
            servers: false,
            profiles: false,
            settings: false,
            port,
            autostart,
            form: None,
            editor: None,
            prompt: None,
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
        match m {
            Manager::Finder => self.finder.visible = true,
            Manager::Reserve => {
                if self.reserve.is_none() {
                    self.reserve = Some(self.model.settings.cascade.clone());
                }
            }
            Manager::Servers => self.servers = true,
            Manager::Profiles => self.profiles = true,
            Manager::Settings => {
                self.settings = true;
                self.port = self.model.settings.port.to_string();
                self.autostart = self.model.autostart();
            }
        }
        self.error = None;
        ctx.send_viewport_cmd_to(m.id(), ViewportCommand::Focus);
        ctx.request_repaint();
    }
    fn poll(&mut self) {
        self.finder.poll();
        self.model.poll();
        if self.updater.poll() {
            self.exit();
            // A secondary viewport can hide the root HWND via ShowWindow. Wake
            // the actual Win32 window so eframe finishes shutdown after the worker.
            self.settings = false;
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
        let panel = Frame::new()
            .inner_margin(Margin::symmetric(12, 12))
            .corner_radius(11.)
            .fill(ctx.style().visuals.panel_fill)
            .stroke(ctx.style().visuals.window_stroke);
        CentralPanel::default().frame(panel).show(ctx, |ui| {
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
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let enabled = self.model.enabled;
                ui.add_enabled_ui(!self.model.busy, |ui| {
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
                if self.model.busy {
                    ui.add(Spinner::new().size(14.));
                }
            });
        });
        if !self.model.settings.profiles.is_empty() {
            ui.add_space(10.);
            ui.horizontal(|ui| {
                ui.label("Профиль");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(!self.model.busy, |ui| {
                        let selected = &self.model.settings.current_profile().name;
                        let picker = profile_button(ui, selected);
                        if picker.clicked() {
                            let items = self
                                .model
                                .settings
                                .profiles
                                .iter()
                                .map(|p| (p.key.clone(), p.name.clone()))
                                .collect();
                            if let Err(err) = self.tray.show_profiles(
                                picker.rect,
                                ctx.pixels_per_point(),
                                items,
                                self.model.settings.profile.clone(),
                            ) {
                                self.model.notice = Some(err.to_string());
                            }
                        }
                        picker.on_hover_text(selected);
                    });
                });
            });
            ui.add_space(10.);
            separator(ui);
        }
        ui.add_space(10.);
        if self.model.settings.cascade.enabled {
            ui.label(self.reserve_status());
        } else if self.model.settings.servers.is_empty() {
            ui.weak("Нет серверов");
        } else {
            let height = (self.model.settings.servers.len().min(8) * 32) as f32;
            Frame::new()
                .outer_margin(Margin::symmetric(-6, 0))
                .show(ui, |ui| {
                    ScrollArea::vertical()
                        .min_scrolled_height(height)
                        .max_height(height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for i in 0..self.model.settings.servers.len() {
                                ui.add_enabled_ui(!self.model.busy, |ui| self.server_row(ui, i));
                            }
                        });
                });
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
                let can_check = !self.model.checking && !self.model.settings.servers.is_empty();
                if ui
                    .add_enabled_ui(can_check, |ui| {
                        menu_row(
                            ui,
                            if self.model.checking {
                                "Проверка…"
                            } else {
                                "Проверить все"
                            },
                        )
                    })
                    .inner
                    .on_hover_text("Проверить HTTPS-соединение через каждый VLESS-сервер")
                    .clicked()
                {
                    self.model.check_all();
                }
                for (text, dest) in [
                    ("Управление серверами…", Manager::Servers),
                    ("Поиск серверов REALITY…", Manager::Finder),
                    ("Автоматическое переключение…", Manager::Reserve),
                    ("Профили…", Manager::Profiles),
                    ("Настройки…", Manager::Settings),
                ] {
                    if menu_row(ui, text).clicked() {
                        self.open(ctx, dest);
                    }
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

    fn server_row(&mut self, ui: &mut Ui, index: usize) {
        let selected = self.model.settings.selected == Some(index);
        let pending = self.model.pending_server == Some(index);
        let name = &self.model.settings.servers[index].name;
        let result = self.model.probe(index);
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::click());
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), selected, name)
        });
        hover(ui, &response);
        let ink = ui.visuals().weak_text_color();
        let dot = pos2(r.left() + 14., r.center().y);
        if pending {
            Spinner::new()
                .size(14.)
                .paint_at(ui, Rect::from_center_size(dot, vec2(14., 14.)));
        } else {
            let stroke = if selected { accent(ui) } else { ink };
            ui.painter()
                .circle_stroke(dot, 6.2, Stroke::new(1.4, stroke));
            if selected {
                ui.painter().circle_filled(dot, 3.4, stroke);
            }
        }
        row_name(
            ui,
            name,
            Rect::from_min_max(
                pos2(r.left() + 32., r.top()),
                pos2(r.right() - 71., r.bottom()),
            ),
            false,
        );
        let latency = match &result {
            Probe::None => "—".into(),
            Probe::Checking => String::new(),
            Probe::Success(ms) => format!("{ms} мс"),
            Probe::Failure(_) => "Ошибка".into(),
        };
        if matches!(result, Probe::Checking) {
            Spinner::new().size(12.).paint_at(
                ui,
                Rect::from_center_size(pos2(r.right() - 12., r.center().y), vec2(12., 12.)),
            );
        } else {
            ui.painter().text(
                pos2(r.right() - 6., r.center().y),
                Align2::RIGHT_CENTER,
                latency,
                FontId::proportional(11.),
                ink,
            );
        }
        let status = if pending {
            if self.model.enabled {
                "Подключение…"
            } else {
                "Выбор…"
            }
        } else if selected {
            if self.model.enabled {
                "Подключён"
            } else {
                "Выбран"
            }
        } else {
            "Выбрать сервер"
        };
        let explanation = match result {
            Probe::None => "Задержка ещё не проверена".into(),
            Probe::Checking => "Проверка соединения через VLESS…".into(),
            Probe::Success(ms) => format!("HTTPS через VLESS: {ms} мс"),
            Probe::Failure(msg) => msg,
        };
        if response
            .on_hover_text(format!("{name} — {status}\n{explanation}"))
            .clicked()
        {
            self.model.choose_server(index, self.hwnd());
        }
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
                Event::Profile(key) => self.model.choose_profile(&key, self.hwnd()),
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
        self.panel(ctx);
        for manager in [
            Manager::Finder,
            Manager::Reserve,
            Manager::Servers,
            Manager::Profiles,
            Manager::Settings,
        ] {
            if self.is_open(manager) {
                self.manager_window(ctx, manager);
            }
        }

        ctx.request_repaint_after(if self.model.busy || self.model.checking || self.exiting {
            Duration::from_millis(90)
        } else {
            Duration::from_millis(500)
        });
    }
}
