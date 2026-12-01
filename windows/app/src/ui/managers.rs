use super::*;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use widgets::Icon;

const EDITOR_ID: &str = "profile-editor";
const MAX_JSON: u64 = 2 * 1024 * 1024;

impl Desktop {
    pub(super) fn is_open(&self, m: Manager) -> bool {
        match m {
            Manager::Finder => self.finder.visible,
            Manager::Reserve => self.reserve.is_some(),
            Manager::Servers => self.servers,
            Manager::Profiles => self.profiles,
            Manager::Settings => self.settings,
        }
    }
    fn close_manager(&mut self, m: Manager) {
        match m {
            Manager::Profiles => {
                self.profiles = false;
                self.editor = None;
            }
            Manager::Servers => {
                self.servers = false;
                self.form = None;
            }
            Manager::Finder => self.finder.visible = false,
            Manager::Reserve => self.reserve = None,
            Manager::Settings => self.settings = false,
        }
        if matches!(
            (&self.prompt, m),
            (Some(Prompt::Server(..)), Manager::Servers)
                | (
                    Some(Prompt::Profile(..) | Prompt::Rename(..)),
                    Manager::Profiles
                )
        ) {
            self.prompt = None;
        }
    }
    pub(super) fn manager_window(&mut self, parent: &Context, m: Manager) {
        let settings = matches!(m, Manager::Settings | Manager::Reserve | Manager::Finder);
        let mut builder = ViewportBuilder::default()
            .with_title(m.title())
            .with_decorations(settings)
            .with_resizable(m != Manager::Settings)
            .with_taskbar(true);
        builder = if m == Manager::Finder {
            builder
                .with_inner_size([640., 550.])
                .with_min_inner_size([480., 355.])
        } else if m == Manager::Reserve {
            builder
                .with_inner_size([470., 314.])
                .with_min_inner_size([440., 314.])
        } else if settings {
            builder.with_inner_size([380., 270.])
        } else {
            builder
                .with_inner_size([480., 320.])
                .with_min_inner_size([440., 240.])
        };
        parent.show_viewport_deferred(m.id(), builder, move |ctx, _| {
            with_ui(|app| app.manager_frame(ctx, m))
        });
    }
    fn manager_frame(&mut self, ctx: &Context, m: Manager) {
        let settings = matches!(m, Manager::Settings | Manager::Reserve | Manager::Finder);
        self.poll();
        if !self.is_open(m) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.close_manager(m);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        }
        if !settings {
            TopBottomPanel::top(Id::new(("management-toolbar", m)))
                .frame(
                    Frame::new()
                        .fill(ctx.style().visuals.panel_fill)
                        .inner_margin(Margin::symmetric(12, 5)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let title = ui.add(Label::new(strong(m.title(), 14.)).sense(Sense::drag()));
                        if title.drag_started() {
                            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::Close, "Закрыть").clicked() {
                                self.close_manager(m);
                            }
                            let hint = if m == Manager::Servers {
                                "Добавить сервер"
                            } else {
                                "Добавить профиль"
                            };
                            let can_add = !(self.model.busy
                                || m == Manager::Servers && self.model.downloading())
                                && (m != Manager::Servers || self.form.is_none())
                                && (m != Manager::Profiles || self.editor.is_none());
                            if ui
                                .add_enabled_ui(can_add, |ui| icon_button(ui, Icon::Plus, hint))
                                .inner
                                .clicked()
                            {
                                self.add_item(m);
                            }
                            let drag = ui.allocate_response(ui.available_size(), Sense::drag());
                            if drag.drag_started() {
                                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                            }
                        });
                    });
                });
        }
        let margin = if settings { 20 } else { 12 };
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(ctx.style().visuals.panel_fill)
                    .inner_margin(margin),
            )
            .show(ctx, |ui| {
                match m {
                    Manager::Finder => self.finder.show(ui, &mut self.model),
                    Manager::Reserve => {
                        self.reserve_page(ui);
                    }
                    Manager::Settings => {
                        ScrollArea::vertical()
                            .auto_shrink([false, true])
                            .show(ui, |ui| self.settings_page(ui));
                    }
                    Manager::Servers if self.form.is_some() => self.server_form(ui),
                    _ => self.list(ui, m),
                }
                if !settings {
                    if let Some(message) = self
                        .error
                        .as_ref()
                        .filter(|e| e.0 == m)
                        .map(|e| &e.1)
                        .or(self.model.notice.as_ref())
                    {
                        ui.add_space(6.);
                        ui.add(
                            Label::new(RichText::new(message).small().color(if settings {
                                ui.visuals().error_fg_color
                            } else {
                                ui.visuals().weak_text_color()
                            }))
                            .selectable(true)
                            .wrap(),
                        );
                    }
                }
                if !settings {
                    let corner = ctx.content_rect().max;
                    let r = Rect::from_min_max(corner - vec2(12., 12.), corner);
                    let resize = ui
                        .interact(r, Id::new(("resize", m)), Sense::drag())
                        .on_hover_cursor(CursorIcon::ResizeNwSe);
                    if resize.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::BeginResize(
                            ResizeDirection::SouthEast,
                        ));
                    }
                }
            });
        self.confirmation(ctx, m);
        if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::W)) {
            self.close_manager(m);
        }
        if m == Manager::Profiles && self.editor.is_some() {
            self.editor_window(ctx);
        }
        if !self.is_open(m) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
        }
        ctx.request_repaint_after(Duration::from_millis(200));
    }
    fn add_item(&mut self, m: Manager) {
        self.error = None;
        if m == Manager::Servers {
            self.form = Some(ServerForm::default());
            return;
        }
        match self.model.new_profile() {
            Ok((key, json)) => {
                let name = serde_json::from_str::<serde_json::Value>(&json)
                    .ok()
                    .and_then(|v| v["name"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| "Новый профиль".into());
                self.editor = Some(Editor {
                    key,
                    name,
                    json,
                    error: None,
                });
            }
            Err(e) => self.error = Some((m, e)),
        }
    }
    fn edit_profile(&mut self, key: String, name: String) {
        match self.model.profile_json(&key) {
            Ok(json) => {
                self.editor = Some(Editor {
                    key,
                    name,
                    json,
                    error: None,
                })
            }
            Err(e) => self.error = Some((Manager::Profiles, e)),
        }
    }
    fn list(&mut self, ui: &mut Ui, m: Manager) {
        let servers = m == Manager::Servers;
        let count = if servers {
            self.model.settings.servers.len()
        } else {
            self.model.settings.profiles.len()
        };
        if servers && self.model.downloading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Загрузка подписки…");
            });
        }
        if count == 0 {
            let r = ui.available_rect_before_wrap();
            draw(
                ui,
                if servers {
                    Icon::Network
                } else {
                    Icon::Profiles
                },
                r.center() - vec2(0., 15.),
                38.,
                ui.visuals().weak_text_color(),
            );
            ui.painter().text(
                r.center() + vec2(0., 20.),
                Align2::CENTER_CENTER,
                if servers {
                    "Нет серверов"
                } else {
                    "Нет профилей"
                },
                FontId::new(16., FontFamily::Name("Semibold".into())),
                ui.visuals().weak_text_color(),
            );
            return;
        }
        let max_height = ui.available_height()
            - if self.model.notice.is_some() || self.error.is_some() {
                33.
            } else {
                0.
            };
        ScrollArea::vertical()
            .id_salt(("list", m))
            .auto_shrink([false, true])
            .max_height(max_height.max(44.))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                ui.add_enabled_ui(
                    !(self.model.busy || servers && self.model.downloading())
                        && (servers || self.editor.is_none()),
                    |ui| {
                        for i in 0..count {
                            let (name, key, selected) = if servers {
                                (
                                    self.model.settings.servers[i].name.clone(),
                                    String::new(),
                                    if self.model.settings.cascade.enabled {
                                        self.model
                                            .priority_index
                                            .and_then(|index| {
                                                self.model.settings.cascade.servers.get(index)
                                            })
                                            .is_some_and(|key| {
                                                self.model.settings.servers[i].key().as_ref()
                                                    == Ok(key)
                                            })
                                    } else {
                                        self.model.settings.selected == Some(i)
                                    },
                                )
                            } else {
                                let p = &self.model.settings.profiles[i];
                                (
                                    p.name.clone(),
                                    p.key.clone(),
                                    self.model.settings.profile == p.key,
                                )
                            };
                            let (r, _) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 44.),
                                Sense::hover(),
                            );
                            if selected {
                                draw(
                                    ui,
                                    Icon::Check,
                                    pos2(r.left() + 14., r.center().y),
                                    14.,
                                    accent(ui),
                                );
                            }
                            let n = if servers { 2 } else { 3 };
                            let start = r.right() - 8. - (n as f32 * 30. - 6.);
                            let name_rect = Rect::from_min_max(
                                pos2(r.left() + 34., r.top()),
                                pos2(start - 8., r.bottom()),
                            );
                            // Long profile names may occupy the second line of the 44-point row.
                            let family = if selected {
                                FontFamily::Name("Semibold".into())
                            } else {
                                FontFamily::Proportional
                            };
                            let mut job = egui::text::LayoutJob::simple_singleline(
                                name.clone(),
                                FontId::new(13., family),
                                ui.visuals().text_color(),
                            );
                            job.wrap = egui::text::TextWrapping {
                                max_width: name_rect.width().max(1.),
                                max_rows: 2,
                                ..Default::default()
                            };
                            let galley = ui.painter().layout_job(job);
                            ui.painter().galley(
                                pos2(
                                    name_rect.left(),
                                    name_rect.center().y - galley.size().y / 2.,
                                ),
                                galley,
                                ui.visuals().text_color(),
                            );
                            let actions = Rect::from_min_max(
                                pos2(start, r.center().y - 12.),
                                pos2(r.right() - 8., r.center().y + 12.),
                            );
                            let mut row = ui.new_child(
                                UiBuilder::new()
                                    .id_salt(("actions", i, m))
                                    .max_rect(actions)
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            row.spacing_mut().item_spacing.x = 6.;
                            if !servers
                                && icon_button(&mut row, Icon::Copy, "Создать копию").clicked()
                            {
                                self.error =
                                    self.model.duplicate_profile(&key).err().map(|e| (m, e));
                            }
                            if icon_button(
                                &mut row,
                                Icon::Edit,
                                if servers {
                                    "Редактировать сервер"
                                } else {
                                    "Редактировать профиль"
                                },
                            )
                            .clicked()
                            {
                                self.error = None;
                                if servers {
                                    self.form = Some(ServerForm {
                                        index: Some(i),
                                        name: name.clone(),
                                        link: String::new(),
                                    });
                                } else {
                                    self.edit_profile(key.clone(), name.clone());
                                }
                            }
                            let more = icon_button(
                                &mut row,
                                Icon::More,
                                if servers {
                                    "Действия с сервером"
                                } else {
                                    "Действия с профилем"
                                },
                            );
                            Popup::menu(&more).show(|ui| {
                                if servers {
                                    if let Some(url) =
                                        self.model.settings.servers[i].subscription.clone()
                                    {
                                        if ui.button("Обновить подписку").clicked()
                                        {
                                            self.error = self
                                                .model
                                                .import_subscription(&url)
                                                .err()
                                                .map(|e| (m, e));
                                            ui.close();
                                        }
                                    }
                                    if ui
                                        .add_enabled(
                                            !selected && !self.model.settings.cascade.enabled,
                                            Button::new("Использовать").frame(false),
                                        )
                                        .clicked()
                                    {
                                        self.model.choose_server(i, self.hwnd());
                                        ui.close();
                                    }
                                } else if ui.button("Переименовать…").clicked() {
                                    self.prompt = Some(Prompt::Rename(key.clone(), name.clone()));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(
                                        servers || !selected,
                                        Button::new("Удалить…").frame(false),
                                    )
                                    .clicked()
                                {
                                    if servers
                                        && selected
                                        && self.model.enabled
                                        && !self.model.settings.cascade.enabled
                                    {
                                        self.error = Some((
                                            m,
                                            "Сначала выберите другой сервер или выключите V2DPI"
                                                .into(),
                                        ));
                                    } else {
                                        self.prompt = Some(if servers {
                                            Prompt::Server(i, name.clone())
                                        } else {
                                            Prompt::Profile(key.clone(), name.clone())
                                        });
                                    }
                                    ui.close();
                                }
                            });
                            ui.painter().hline(
                                (r.left() + 34.)..=r.right(),
                                r.bottom(),
                                ui.visuals().widgets.noninteractive.bg_stroke,
                            );
                        }
                    },
                );
            });
    }
    fn server_form(&mut self, ui: &mut Ui) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let editing = form.index.is_some();
        ui.spacing_mut().item_spacing.y = 12.;
        ui.label(strong(
            if editing {
                "Изменить сервер"
            } else {
                "Добавить сервер или подписку"
            },
            15.,
        ));
        let subscription = !editing && is_subscription(&form.link);
        let name = ui.add_enabled(
            !subscription,
            TextEdit::singleline(&mut form.name)
                .desired_width(f32::INFINITY)
                .hint_text("Название сервера")
                .char_limit(160),
        );
        let focus = ui.make_persistent_id("new-server-focus");
        if !ui.data(|s| s.get_temp::<bool>(focus).unwrap_or(false)) {
            name.request_focus();
            ui.data_mut(|s| s.insert_temp(focus, true));
        }
        if !self.model.enabled
            || !form
                .index
                .is_some_and(|i| self.model.settings.uses_server(i))
        {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 89.).max(80.);
                ui.add(
                    TextEdit::singleline(&mut form.link)
                        .password(true)
                        .desired_width(width)
                        .char_limit(16384)
                        .hint_text(if editing {
                            "Новая ссылка vless://"
                        } else {
                            "vless:// или ссылка на подписку"
                        }),
                );
                if ui.button("Вставить").clicked() {
                    match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                        Ok(link) => form.link = link.trim().to_owned(),
                        Err(_) => {
                            self.error =
                                Some((Manager::Servers, "В буфере обмена нет текста".into()))
                        }
                    }
                }
            });
            if editing {
                ui.small("Оставьте ссылку пустой, чтобы изменить только название.");
            }
        }
        let mut save = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                save = ui
                    .add_enabled(
                        !self.model.busy,
                        Button::new(if subscription {
                            "Загрузить подписку"
                        } else {
                            "Сохранить"
                        }),
                    )
                    .clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter));
                cancel = ui.button("Отмена").clicked() || ui.input(|i| i.key_pressed(Key::Escape));
            })
        });
        if save {
            let result = if !editing && is_subscription(&form.link) {
                self.model.import_subscription(&form.link)
            } else {
                self.model.save_server(form.index, &form.name, &form.link)
            };
            match result {
                Ok(()) => cancel = true,
                Err(e) => self.error = Some((Manager::Servers, e)),
            }
        }
        if cancel {
            self.form = None;
            self.error = None;
            ui.data_mut(|s| s.remove::<bool>(focus));
        }
    }

    fn confirmation(&mut self, ctx: &Context, m: Manager) {
        let applies = matches!(
            (&self.prompt, m),
            (Some(Prompt::Server(..)), Manager::Servers)
                | (
                    Some(Prompt::Profile(..) | Prompt::Rename(..)),
                    Manager::Profiles
                )
        );
        if !applies {
            return;
        }
        let prompt = self.prompt.as_mut().unwrap();
        let mut apply = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new(("confirm", m))).show(ctx, |ui| {
            ui.set_width(260.);
            let title = match prompt {
                Prompt::Server(..) => "Удалить сервер из V2DPI?",
                Prompt::Profile(..) => "Удалить профиль?",
                Prompt::Rename(..) => "Название профиля",
            };
            ui.label(strong(title, 15.));
            match prompt {
                Prompt::Server(_, name) | Prompt::Profile(_, name) => {
                    ui.label(name.as_str());
                }
                Prompt::Rename(_, name) => {
                    ui.add(
                        TextEdit::singleline(name)
                            .hint_text("Название")
                            .desired_width(f32::INFINITY),
                    );
                }
            }
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                apply = ui
                    .button(if matches!(prompt, Prompt::Rename(..)) {
                        "Сохранить"
                    } else {
                        "Удалить"
                    })
                    .clicked();
                cancel = ui.button("Отмена").clicked();
            });
        });
        if apply {
            let result = match prompt {
                Prompt::Server(i, _) => self.model.remove_server(*i),
                Prompt::Profile(k, _) => self.model.remove_profile(k),
                Prompt::Rename(k, name) => self.model.rename_profile(k, name),
            };
            self.error = result.err().map(|e| (m, e));
            self.prompt = None;
        } else if cancel || modal.should_close() {
            self.prompt = None;
        }
    }

    pub(super) fn reserve_status(&self) -> String {
        if !self.model.enabled {
            return "Автоматическое переключение включено".into();
        }
        let settings = &self.model.settings;
        self.model
            .priority_index
            .and_then(|i| settings.cascade.servers.get(i))
            .and_then(|key| {
                settings
                    .servers
                    .iter()
                    .find(|s| s.key().as_ref() == Ok(key))
            })
            .map(|s| format!("Активен: {}", s.name))
            .unwrap_or_else(|| "Ожидание доступного сервера".into())
    }

    fn reserve_page(&mut self, ui: &mut Ui) {
        let Some(draft) = self.reserve.as_mut() else {
            return;
        };
        let settings = &self.model.settings;
        let servers: Vec<_> = settings
            .servers
            .iter()
            .filter_map(|s| Some((s.key().ok()?, s.name.as_str())))
            .collect();
        ui.add_enabled_ui(!self.model.busy, |ui| {
            ui.checkbox(&mut draft.enabled, RichText::new("Автоматически выбирать доступный сервер").strong());
            ui.add_space(6.);
            ui.weak("Первый доступный сервер принимает новые соединения. После минуты стабильной работы приоритетный сервер снова становится активным.");
            ui.add_space(12.);
            let can_add = draft.servers.len() < 3 && servers.iter().any(|(key, _)| !draft.servers.contains(key));
            ui.horizontal(|ui| {
                ui.strong("Порядок серверов");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(can_add, |ui| {
                        ui.menu_button("Добавить сервер", |ui| {
                            for (key, name) in &servers {
                                if !draft.servers.contains(key) && ui.button(*name).clicked() {
                                    draft.servers.push(key.clone());
                                    ui.close();
                                }
                            }
                        });
                    });
                });
            });
            ui.separator();
            if draft.servers.is_empty() {
                ui.add_space(6.);
                ui.vertical_centered(|ui| {
                    ui.weak(if servers.len() < 2 {
                        "Добавьте хотя бы два VLESS-сервера в разделе «Управление серверами»."
                    } else {
                        "Выберите основной сервер, затем добавьте резервный."
                    });
                });
            }
            let mut action = None;
            for (index, key) in draft.servers.iter().enumerate() {
                let name = servers.iter().find(|(k, _)| k == key)
                    .map_or("Сервер удалён", |(_, name)| *name);
                ui.horizontal(|ui| {
                    ui.weak((index + 1).to_string());
                    let label = Label::new(name).halign(Align::Min).truncate();
                    ui.add_sized([ui.available_width() - 105., 28.], label);
                    if ui.add_enabled(index > 0, Button::new("↑")).on_hover_text("Повысить приоритет").clicked() {
                        action = Some((index, Some(index - 1)));
                    }
                    if ui.add_enabled(index + 1 < draft.servers.len(), Button::new("↓")).on_hover_text("Понизить приоритет").clicked() {
                        action = Some((index, Some(index + 1)));
                    }
                    if ui.button("−").on_hover_text("Убрать из списка").clicked() {
                        action = Some((index, None));
                    }
                });
            }
            if let Some((index, destination)) = action {
                if let Some(other) = destination {
                    draft.servers.swap(index, other);
                } else {
                    draft.servers.remove(index);
                }
            }
        });
        let dirty = *draft != settings.cascade;
        let valid = !draft.enabled
            || ((2..=3).contains(&draft.servers.len())
                && draft
                    .servers
                    .iter()
                    .all(|k| servers.iter().any(|(key, _)| key == k)));
        let copy = draft.clone();
        ui.add_space(10.);
        if let Some((Manager::Reserve, err)) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        } else if let Some(err) = &self.model.notice {
            ui.weak(err);
        } else if settings.cascade.enabled {
            ui.weak(self.reserve_status());
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled(dirty && valid && !self.model.busy, Button::new("Сохранить"))
                .clicked()
            {
                self.error = self
                    .model
                    .configure_cascade(copy)
                    .err()
                    .map(|e| (Manager::Reserve, e));
            }
        });
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = if self
            .error
            .as_ref()
            .is_some_and(|e| e.0 == Manager::Settings)
            || self.model.notice.is_some()
        {
            8.
        } else {
            14.
        };
        ui.horizontal(|ui| {
            ui.label("Автозапуск");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if switch(
                    ui,
                    self.autostart,
                    "Запускать V2DPI автоматически при входе в Windows",
                )
                .clicked()
                {
                    let on = !self.autostart;
                    self.error = self
                        .model
                        .set_autostart(on)
                        .err()
                        .map(|e| (Manager::Settings, e));
                    self.autostart = self.model.autostart();
                }
            });
        });
        separator(ui);
        ui.horizontal(|ui| {
            ui.label("Локальный порт");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(
                    TextEdit::singleline(&mut self.port)
                        .hint_text("1024–65535")
                        .desired_width(94.)
                        .char_limit(5),
                );
            });
        });
        if let Some(error) = self
            .error
            .as_ref()
            .filter(|e| e.0 == Manager::Settings)
            .map(|e| &e.1)
            .or(self.model.notice.as_ref())
        {
            ui.add(
                Label::new(
                    RichText::new(error)
                        .small()
                        .color(ui.visuals().error_fg_color),
                )
                .wrap(),
            );
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let changed = self.port != self.model.settings.port.to_string();
                if ui
                    .add_enabled(!self.model.busy && changed, Button::new("Применить"))
                    .clicked()
                {
                    let hwnd = self.hwnd();
                    let result = self
                        .port
                        .trim()
                        .parse::<u16>()
                        .map_err(|_| "Введите номер порта".to_owned())
                        .and_then(|p| self.model.set_port(p, hwnd));
                    self.error = result.err().map(|e| (Manager::Settings, e));
                    if self.error.is_none() {
                        self.port = self.model.settings.port.to_string();
                    }
                }
                if self.model.busy {
                    ui.add(Spinner::new().size(14.));
                }
            });
        });
        separator(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Версия {}", crate::update::VERSION));
            if let Some(version) = self.updater.available() {
                if ui
                    .add_enabled(
                        !self.updater.working(),
                        Button::new(format!("Обновить до {version}")),
                    )
                    .clicked()
                {
                    self.updater.download();
                }
            } else if ui
                .add_enabled(!self.updater.working(), Button::new("Проверить обновления"))
                .clicked()
            {
                self.updater.check();
            }
        });
        if !self.updater.status.is_empty() {
            ui.small(&self.updater.status);
        }
    }

    pub(super) fn editor_window(&mut self, parent: &Context) {
        let Some(editor) = &self.editor else { return };
        let viewport = ViewportBuilder::default()
            .with_title(format!("Профиль: {}", editor.name))
            .with_decorations(false)
            .with_inner_size([720., 500.])
            .with_min_inner_size([580., 360.]);
        parent.show_viewport_deferred(ViewportId::from_hash_of(EDITOR_ID), viewport, |ctx, _| {
            with_ui(|app| app.editor_frame(ctx))
        });
    }
    fn editor_frame(&mut self, ctx: &Context) {
        let hwnd = self.hwnd();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut close = false;
        if ctx.input(|i| i.viewport().close_requested() || i.key_pressed(Key::Escape)) {
            self.editor = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(Manager::Profiles.id());
            return;
        }
        CentralPanel::default()
            .frame(
                Frame::new()
                    .inner_margin(20)
                    .fill(ctx.style().visuals.panel_fill),
            )
            .show(ctx, |ui| {
                let heading = ui.add(
                    Label::new(strong(&format!("Профиль: {}", editor.name), 20.))
                        .sense(Sense::drag()),
                );
                if heading.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                ui.label(
                    RichText::new("Пути к спискам: [списки]/имя.txt.")
                        .small()
                        .weak(),
                );
                let available =
                    ui.available_height() - if editor.error.is_some() { 74. } else { 40. };
                Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(ui.visuals().widgets.inactive.bg_stroke)
                    .inner_margin(5)
                    .show(ui, |ui| {
                        ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .max_height(available.max(100.) - 10.)
                            .show(ui, |ui| {
                                let edit = TextEdit::multiline(&mut editor.json)
                                    .id_salt(EDITOR_ID)
                                    .font(FontId::monospace(12.))
                                    .desired_width(f32::INFINITY)
                                    .frame(false)
                                    .code_editor()
                                    .lock_focus(true);
                                ui.add(edit);
                            });
                    });
                if let Some(e) = &editor.error {
                    ui.label(RichText::new(e).small().color(ui.visuals().error_fg_color));
                }
                ui.horizontal(|ui| {
                    if ui.button("Открыть файл…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("JSON", &["json"])
                            .pick_file()
                        {
                            match read_json(&path) {
                                Ok(json) => {
                                    editor.json = json;
                                    editor.error = None;
                                }
                                Err(e) => editor.error = Some(e),
                            }
                        }
                    }
                    if ui.button("Сохранить в файл…").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_file_name("v2dpi-configuration.json")
                            .add_filter("JSON", &["json"])
                            .save_file()
                        {
                            editor.error = write_json(&path, &editor.json).err();
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.model.busy, Button::new("Проверить и применить"))
                            .clicked()
                        {
                            match self.model.save_profile(&editor.key, &editor.json, hwnd) {
                                Ok(()) => close = true,
                                Err(e) => {
                                    editor.error = Some(format!("Конфигурация не применена: {e}"))
                                }
                            }
                        }
                        if ui.button("Отмена").clicked() {
                            close = true;
                        }
                    });
                });
            });
        if close {
            self.editor = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(Manager::Profiles.id());
        }
    }
}
fn read_json(path: &Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(MAX_JSON + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_JSON {
        return Err("Размер профиля превышает 2 МиБ".into());
    }
    String::from_utf8(bytes).map_err(|_| "Для профиля требуется кодировка UTF-8".into())
}
fn write_json(path: &Path, json: &str) -> Result<(), String> {
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let result = f.write_all(json.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    let result = result.and_then(|_| unsafe {
        if MoveFileExW(
            wide(&temporary).as_ptr(),
            wide(path).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        ) == 0
        {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|e| e.to_string())
}

fn is_subscription(link: &str) -> bool {
    link.trim()
        .split_once("://")
        .is_some_and(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))
}
