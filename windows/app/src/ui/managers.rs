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
    pub(super) fn manager_window(&self, parent: &Context) {
        let builder = ViewportBuilder::default()
            .with_title("V2DPI")
            .with_inner_size([980., 690.])
            .with_min_inner_size([760., 480.])
            .with_taskbar(true);
        parent.show_viewport_deferred(Manager::window_id(), builder, |ctx, _| {
            with_ui(|app| app.manager_frame(ctx))
        });
    }

    fn manager_frame(&mut self, ctx: &Context) {
        self.poll();
        if self.page.is_none()
            || ctx.input(|i| i.viewport().close_requested())
            || ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::W))
        {
            self.page = None;
            self.form = None;
            self.prompt = None;
            self.editor = None;
            self.error = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        }
        self.paste_subscription(ctx);
        let surface = ctx.style().visuals.extreme_bg_color;
        let width = (ctx.content_rect().width() * 0.42).round();
        SidePanel::right("connection-panel")
            .exact_width(width)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(surface)
                    .inner_margin(Margin::symmetric(22, 28)),
            )
            .show(ctx, |ui| self.connection_panel(ui));
        let page = self.page.unwrap();
        CentralPanel::default()
            .frame(Frame::central_panel(&ctx.style()).inner_margin(18))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let active = if page == Manager::Finder {
                        Manager::Servers
                    } else {
                        page
                    };
                    for tab in [Manager::Servers, Manager::Profiles, Manager::Settings] {
                        if ui.selectable_label(active == tab, tab.title()).clicked() {
                            self.select_page(tab);
                        }
                    }
                });
                ui.add_space(8.);
                ui.separator();
                ui.add_space(8.);
                if page != Manager::Servers {
                    ui.horizontal(|ui| {
                        if page == Manager::Finder && ui.button("‹  Серверы").clicked() {
                            self.select_page(Manager::Servers);
                        }
                        ui.heading(page.title());
                        if page == Manager::Profiles && self.editor.is_none() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add_enabled(
                                        !self.model.show_busy(),
                                        Button::new("Добавить профиль"),
                                    )
                                    .clicked()
                                {
                                    self.add_item(page);
                                }
                            });
                        }
                    });
                    ui.add_space(8.);
                }
                if matches!(page, Manager::Servers | Manager::Profiles) {
                    if let Some(msg) = self
                        .error
                        .as_ref()
                        .filter(|e| e.0 == page)
                        .map(|e| &e.1)
                        .or(self.model.notice.as_ref())
                    {
                        ui.small(msg);
                    }
                }
                match page {
                    Manager::Servers if self.form.is_some() => {
                        ScrollArea::vertical().show(ui, |ui| self.server_form(ui));
                    }
                    Manager::Servers => {
                        self.server_list_header(ui);
                        ScrollArea::vertical()
                            .id_salt("server-catalog")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.list(ui, page);
                                if self.finder.show_results(ui, &mut self.model) {
                                    self.select_page(Manager::Finder);
                                }
                            });
                    }
                    Manager::Finder => self.finder.show_options(ui, &mut self.model),
                    Manager::Profiles if self.editor.is_some() => {
                        let height = ui.available_height();
                        ScrollArea::vertical()
                            .id_salt("profile-page")
                            .show(ui, |ui| self.editor_page(ui, height));
                    }
                    Manager::Profiles => {
                        ScrollArea::vertical()
                            .id_salt("profile-list")
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.list(ui, page));
                    }
                    Manager::Settings => {
                        ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                self.settings_page(ui);
                            });
                    }
                }
            });
        self.confirmation(ctx, page);
        self.priority_editor(ctx);
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn connection_panel(&mut self, ui: &mut Ui) {
        const DIAMETER: f32 = 144.;
        let space = ((ui.available_height() - DIAMETER - 120.) * 0.5).max(0.);
        ui.add_space(space);
        ui.vertical_centered(|ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(DIAMETER, DIAMETER), Sense::click());
            let center = rect.center();
            let ink = ui.visuals().text_color();
            let fill = ui.visuals().extreme_bg_color;
            let on = self.model.enabled;
            let label = if self.model.show_busy() {
                "Подождите…"
            } else if on {
                "Отключить"
            } else {
                "Подключить"
            };
            response
                .widget_info(|| WidgetInfo::labeled(WidgetType::Button, !self.model.busy, label));
            let painter = ui.painter();
            let accent = if on { accent(ui) } else { ink };
            painter.circle_filled(
                center,
                72.,
                fill.lerp_to_gamma(ink, if response.hovered() { 0.16 } else { 0.09 }),
            );
            painter.circle(
                center,
                66.,
                fill,
                Stroke::new(
                    if on { 2.0_f32 } else { 1.0_f32 },
                    if on {
                        accent
                    } else {
                        fill.lerp_to_gamma(ink, 0.2)
                    },
                ),
            );
            let origin = center - vec2(0., 10.);
            let arc = (0..=32)
                .map(|i| {
                    let t = -std::f32::consts::FRAC_PI_4
                        + i as f32 * std::f32::consts::TAU * 0.75 / 32.;
                    origin + vec2(t.cos(), t.sin()) * 12.
                })
                .collect();
            painter.add(Shape::line(arc, Stroke::new(2.5_f32, accent)));
            painter.line_segment(
                [origin - vec2(0., 15.), origin - vec2(0., 1.)],
                Stroke::new(2.5_f32, accent),
            );
            painter.text(
                center + vec2(0., 20.),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(13.),
                ink,
            );
            if response.clicked() && !self.model.busy {
                self.model.toggle(self.hwnd());
            }
        });
        ui.add_space(space);
        ui.add_enabled_ui(!self.model.show_busy(), |ui| {
            lock_during_switch(ui, self.model.busy);
            let settings = &self.model.settings;
            let selected = settings.selected.filter(|_| !settings.cascade.enabled);
            let name = if settings.cascade.enabled {
                "Автовыбор"
            } else {
                selected
                    .and_then(|i| settings.servers.get(i))
                    .map_or("Нет серверов", |s| s.name.as_str())
            };
            selection_caption(ui, "Сервер", self.model.switching_server());
            let mut choice = None;
            ui.add_enabled_ui(!settings.servers.is_empty(), |ui| {
                ComboBox::from_id_salt("connection-server")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if ui
                            .add_enabled(
                                settings.servers.len() >= 2,
                                Button::selectable(settings.cascade.enabled, "Автовыбор"),
                            )
                            .clicked()
                        {
                            choice = Some(None);
                        }
                        for (i, server) in settings.servers.iter().enumerate() {
                            if ui
                                .selectable_label(selected == Some(i), &server.name)
                                .clicked()
                            {
                                choice = Some(Some(i));
                            }
                        }
                    });
            });
            ui.add_space(6.);
            selection_caption(ui, "Профиль", self.model.switching_profile());
            let mut key = settings.profile.clone();
            ComboBox::from_id_salt("connection-profile")
                .width(ui.available_width())
                .truncate()
                .selected_text(
                    settings
                        .current_profile()
                        .map_or("Выбрать профиль", |p| p.name.as_str()),
                )
                .show_ui(ui, |ui| {
                    for (id, name) in self.model.profile_choices() {
                        ui.selectable_value(&mut key, id, name);
                    }
                });
            if key != settings.profile {
                self.model.choose_profile(&key, self.hwnd());
            }
            match choice {
                Some(Some(i)) => self.model.choose_server(i, self.hwnd()),
                Some(None) if !self.model.settings.cascade.enabled => {
                    self.model.notice = self.model.set_auto_switch(true).err()
                }
                _ => {}
            }
        });
    }

    fn server_list_header(&mut self, ui: &mut Ui) {
        let count = self.model.settings.servers.len();
        let compact = ui.available_width() < 550.;
        ui.horizontal(|ui| {
            ui.heading("Серверы");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = if compact {
                    "+"
                } else {
                    "Добавить сервер"
                };
                if ui
                    .add_enabled(
                        !(self.model.show_busy() || self.model.downloading()),
                        Button::new(add),
                    )
                    .on_hover_text("Добавить сервер")
                    .clicked()
                {
                    self.add_item(Manager::Servers);
                }
                if ui
                    .add_enabled(
                        !self.model.busy && !self.model.checking && count > 0,
                        Button::new("Проверить"),
                    )
                    .clicked()
                {
                    self.model.check_servers(None);
                }
                if ui
                    .add_enabled(
                        count >= 2 && !self.model.show_busy(),
                        Button::new(if compact { "↕" } else { "Приоритет" }),
                    )
                    .on_hover_text("Приоритет автопереключения")
                    .clicked()
                {
                    let settings = &self.model.settings;
                    self.priority_draft = Some(
                        settings
                            .priority_indices()
                            .into_iter()
                            .map(|i| {
                                let s = &settings.servers[i];
                                (s.uri.clone(), s.name.clone())
                            })
                            .collect(),
                    );
                }
            });
        });
        ui.add_space(8.);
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
        let mut indices: Vec<_> = (0..count).collect();
        if !servers {
            ui.horizontal(|ui| {
                ui.strong("Рекомендуемые");
                if ui
                    .add_enabled(!self.model.checking_catalog(), Button::new("Обновить"))
                    .clicked()
                {
                    self.model.refresh_catalog();
                }
                if let Some(message) = &self.model.catalog_status {
                    ui.weak(message);
                }
            });
            let mut choice = None;
            let mut copy = None;
            for entry in &self.model.catalog.profiles {
                let key = entry.key();
                let selected = self.model.settings.profile == key;
                ui.horizontal(|ui| {
                    let response = ui.selectable_label(selected, entry.name());
                    if response.clicked()
                        || (selected
                            && !self.model.uses_latest(entry)
                            && ui.button("Обновить профиль").clicked())
                    {
                        choice = Some(key.clone());
                    }
                    ui.menu_button("⋯", |ui| {
                        if ui.button("Создать копию").clicked() {
                            copy = Some(key);
                            ui.close();
                        }
                    });
                });
            }
            if let Some(key) = choice {
                self.model.choose_profile(&key, self.hwnd());
            }
            if let Some(key) = copy {
                self.error = self.model.copy_recommended(&key).err().map(|e| (m, e));
            }
            indices.retain(|&i| {
                !self
                    .model
                    .is_recommended(&self.model.settings.profiles[i].key)
            });
            if !indices.is_empty() {
                ui.separator();
                ui.strong("Мои профили");
            }
        }
        if indices.is_empty() {
            return;
        }
        let settings = &self.model.settings;
        let active = if servers && settings.cascade.enabled {
            self.model
                .priority_index
                .and_then(|rank| settings.priority_indices().get(rank).copied())
        } else {
            None
        };
        if servers {
            indices.sort_by_key(|&i| settings.servers[i].subscription.as_deref());
        }
        let mut moved = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.add_enabled_ui(
                !(self.model.show_busy() || servers && self.model.downloading())
                    && (servers || self.editor.is_none()),
                |ui| {
                    lock_during_switch(ui, self.model.busy);
                    let mut expanded = true;
                    for (position, &i) in indices.iter().enumerate() {
                        if servers {
                            if let Some(source) =
                                self.model.settings.servers[i].subscription.as_deref()
                            {
                                if position == 0
                                    || self.model.settings.servers[indices[position - 1]]
                                        .subscription
                                        .as_deref()
                                        != Some(source)
                                {
                                    let url = source.to_owned();
                                    let name = v2dpi_windows_network::subscription_host(&url);
                                    let state_id = ui.make_persistent_id(("subscription", &url));
                                    expanded = group_header(ui, state_id, &name, |ui| {
                                        if ui
                                            .button("↻")
                                            .on_hover_text("Обновить подписку")
                                            .clicked()
                                        {
                                            self.error = self
                                                .model
                                                .import_subscription(&url)
                                                .err()
                                                .map(|e| (m, e));
                                        }
                                        if ui
                                            .add_enabled(
                                                !self.model.busy && !self.model.checking,
                                                Button::new("Пинг"),
                                            )
                                            .on_hover_text("Проверить серверы подписки")
                                            .clicked()
                                        {
                                            self.model.check_servers(Some(&url));
                                        }
                                    });
                                }
                                if !expanded {
                                    continue;
                                }
                            }
                        }
                        let (name, key, selected) = if servers {
                            (
                                self.model.settings.servers[i].name.clone(),
                                String::new(),
                                if self.model.settings.cascade.enabled {
                                    active == Some(i)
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
                        let row_height = if servers { 44. } else { 50. };
                        let (mut r, row_response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), row_height),
                            Sense::hover(),
                        );
                        if servers && self.model.settings.servers[i].subscription.is_some() {
                            draw_group_guide(ui, r);
                            r.min.x += f32::from(GROUP_INDENT);
                        }
                        {
                            let tile = Rect::from_center_size(
                                pos2(r.left() + 15., r.center().y),
                                vec2(30., 30.),
                            );
                            ui.painter().rect_filled(
                                tile,
                                7.,
                                ui.visuals()
                                    .extreme_bg_color
                                    .lerp_to_gamma(ui.visuals().text_color(), 0.09),
                            );
                            let (icon, color) = if selected {
                                (Icon::Check, accent(ui))
                            } else {
                                (
                                    if servers {
                                        Icon::Server
                                    } else {
                                        Icon::Profiles
                                    },
                                    ui.visuals().weak_text_color(),
                                )
                            };
                            draw(ui, icon, tile.center(), 16., color);
                        }
                        let start = r.right() - (2. * 24. + 6.);
                        let name_rect = Rect::from_min_max(
                            pos2(r.left() + 38., r.top()),
                            pos2(start - if servers { 80. } else { 8. }, r.bottom()),
                        );
                        // Long profile names may occupy the second line of the 44-point row.
                        let family = if servers && selected {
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
                            max_rows: if servers { 1 } else { 2 },
                            ..Default::default()
                        };
                        let galley = ui.painter().layout_job(job);
                        ui.painter().galley(
                            pos2(
                                name_rect.left(),
                                if servers {
                                    name_rect.top() + 4.
                                } else {
                                    name_rect.center().y - galley.size().y / 2.
                                },
                            ),
                            galley,
                            ui.visuals().text_color(),
                        );
                        if servers {
                            let color = ui.visuals().weak_text_color();
                            if let Ok(host) = v2dpi_windows_network::server_host(
                                &self.model.settings.servers[i].uri,
                            ) {
                                ui.painter().with_clip_rect(name_rect).text(
                                    pos2(name_rect.left(), r.center().y + 1.),
                                    Align2::LEFT_TOP,
                                    host,
                                    FontId::monospace(11.),
                                    color,
                                );
                            }
                            let status = match self.model.probe(i) {
                                Probe::Success(ms) => format!("{ms} мс"),
                                Probe::Checking => "Проверка…".into(),
                                Probe::Failure(_) => "Ошибка".into(),
                                Probe::None => String::new(),
                            };
                            ui.painter().text(
                                pos2(start - 8., r.center().y),
                                Align2::RIGHT_CENTER,
                                status,
                                FontId::proportional(11.),
                                color,
                            );
                        }
                        let mut label_area = name_rect;
                        if servers {
                            label_area.min.x = r.left();
                        }
                        let response = ui.interact(
                            label_area,
                            ui.make_persistent_id(("select", m, i)),
                            Sense::click_and_drag(),
                        );
                        response.dnd_set_drag_payload(position);
                        if let Some(source) = row_response.dnd_hover_payload::<usize>() {
                            if *source < indices.len()
                                && (!servers
                                    || self.model.settings.servers[indices[*source]].subscription
                                        == self.model.settings.servers[i].subscription)
                            {
                                let below = ui.input(|input| {
                                    input
                                        .pointer
                                        .hover_pos()
                                        .is_some_and(|p| p.y >= r.center().y)
                                });
                                let insertion = position + usize::from(below);
                                let to = insertion - usize::from(*source < insertion);
                                if to != *source {
                                    ui.painter().hline(
                                        r.x_range(),
                                        if below { r.bottom() } else { r.top() },
                                        (2., accent(ui)),
                                    );
                                }
                                row_response.scroll_to_me(None);
                                if row_response.dnd_release_payload::<usize>().is_some() {
                                    moved = Some((indices[*source], indices[to]));
                                }
                            }
                        }
                        if !selected
                            && !(servers && self.model.settings.cascade.enabled)
                            && response.clicked()
                        {
                            if servers {
                                self.model.choose_server(i, self.hwnd());
                            } else {
                                self.model.choose_profile(&key, self.hwnd());
                            }
                        }
                        let actions = Rect::from_min_max(
                            pos2(start, r.center().y - 12.),
                            pos2(r.right(), r.center().y + 12.),
                        );
                        let mut row = ui.new_child(
                            UiBuilder::new()
                                .id_salt(("actions", i, m))
                                .max_rect(actions)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        row.spacing_mut().item_spacing.x = 6.;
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
                            } else {
                                if ui.button("Создать копию").clicked() {
                                    self.error =
                                        self.model.duplicate_profile(&key).err().map(|e| (m, e));
                                    ui.close();
                                }
                                if ui.button("Переименовать…").clicked() {
                                    self.prompt = Some(Prompt::Rename(key.clone(), name.clone()));
                                    ui.close();
                                }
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
                                        "Сначала выберите другой сервер или выключите V2DPI".into(),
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
                            name_rect.left()..=r.right(),
                            r.bottom(),
                            ui.visuals().widgets.noninteractive.bg_stroke,
                        );
                    }
                },
            );
        });
        if let Some((from, to)) = moved {
            self.error = (if servers {
                self.model.move_server(from, to)
            } else {
                self.model.move_profile(from, to)
            })
            .err()
            .map(|e| (m, e));
        }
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
            let result = if subscription {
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
            .and_then(|rank| settings.priority_indices().get(rank).copied())
            .map(|i| format!("Активен: {}", settings.servers[i].name))
            .unwrap_or_else(|| "Ожидание доступного сервера".into())
    }

    fn priority_editor(&mut self, ctx: &Context) {
        let Some(draft) = self.priority_draft.as_mut() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let modal = Modal::new(Id::new("server-priority")).show(ctx, |ui| {
            ui.set_width(300.);
            ui.heading("Приоритет автопереключения");
            let mut moved = None;
            ScrollArea::vertical().max_height(280.).show(ui, |ui| {
                for (i, (_, name)) in draft.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.weak((i + 1).to_string());
                        ui.add_sized(
                            [ui.available_width() - 76., 24.],
                            Label::new(name).truncate(),
                        );
                        if ui
                            .add_enabled(i > 0, Button::new("↑"))
                            .on_hover_text("Выше")
                            .clicked()
                        {
                            moved = Some((i, i - 1));
                        }
                        if ui
                            .add_enabled(i + 1 < draft.len(), Button::new("↓"))
                            .on_hover_text("Ниже")
                            .clicked()
                        {
                            moved = Some((i, i + 1));
                        }
                    });
                }
            });
            if let Some((a, b)) = moved {
                draft.swap(a, b);
            }
            ui.horizontal(|ui| {
                cancel = ui.button("Отмена").clicked();
                save = ui
                    .add_enabled(!self.model.busy, Button::new("Сохранить"))
                    .clicked();
            });
        });
        if save {
            let order = draft.iter().map(|(uri, _)| uri.clone()).collect::<Vec<_>>();
            self.error = self
                .model
                .set_priority(&order)
                .err()
                .map(|e| (Manager::Servers, e));
        }
        if save || cancel || modal.should_close() {
            self.priority_draft = None;
        }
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
            ui.label("Тема");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (choice, name) in [
                    (AppTheme::Dark, "Тёмная"),
                    (AppTheme::Light, "Светлая"),
                    (AppTheme::System, "Системная"),
                ] {
                    let selected = self.model.settings.theme == choice;
                    let ink = ui.visuals().text_color();
                    let surface = ui.visuals().extreme_bg_color;
                    let button = Button::selectable(
                        selected,
                        RichText::new(name).color(if selected { surface } else { ink }),
                    )
                    .fill(if selected {
                        ink
                    } else {
                        ui.visuals().faint_bg_color
                    });
                    if ui.add_enabled(!self.model.show_busy(), button).clicked() && !self.model.busy
                    {
                        match self.model.set_theme(choice) {
                            Ok(()) => ui.ctx().set_theme(choice.preference()),
                            Err(e) => self.error = Some((Manager::Settings, e)),
                        }
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("Палитра");
            let dark = ui.visuals().dark_mode;
            let stored = if dark {
                &self.model.settings.dark_preset
            } else {
                &self.model.settings.light_preset
            };
            let current = preset(stored, dark);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.model.show_busy(), |ui| {
                    lock_during_switch(ui, self.model.busy);
                    let button = palette_row(ui, current, dark, false, true);
                    Popup::menu(&button).width(232.).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        ScrollArea::vertical().max_height(320.).show(ui, |ui| {
                            let available = presets().iter().filter(|p| p.colors(dark).is_some());
                            for choice in available
                                .clone()
                                .filter(|p| p.id != "codex")
                                .chain(available.filter(|p| p.id == "codex"))
                            {
                                if palette_row(ui, choice, dark, choice.id == current.id, false)
                                    .clicked()
                                {
                                    match self.model.set_palette(dark, &choice.id) {
                                        Ok(()) => apply_palettes(
                                            ui.ctx(),
                                            &self.model.settings.light_preset,
                                            &self.model.settings.dark_preset,
                                        ),
                                        Err(e) => self.error = Some((Manager::Settings, e)),
                                    }
                                    ui.close();
                                }
                            }
                        });
                    });
                });
            });
        });
        separator(ui);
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
        let saved_port = self.model.settings.port.to_string();
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label("Локальный порт");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.model.show_busy(), |ui| {
                    lock_during_switch(ui, self.model.busy);
                    Frame::group(ui.style())
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(90., 24.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    let edit = ui.add(
                                        TextEdit::singleline(&mut self.port)
                                            .desired_width(60.)
                                            .frame(false)
                                            .char_limit(5),
                                    );
                                    if edit.lost_focus() || edit.has_focus() {
                                        if ui.input(|i| i.key_pressed(Key::Escape)) {
                                            self.port.clone_from(&saved_port);
                                            self.error = None;
                                        } else if ui.input(|i| i.key_pressed(Key::Enter)) {
                                            save = true;
                                        }
                                    }
                                    if edit.changed() {
                                        self.error = None;
                                    }
                                    if self.port != saved_port
                                        && icon_button(ui, Icon::Check, "Сохранить порт").clicked()
                                    {
                                        save = true;
                                    }
                                },
                            );
                        });
                });
            });
        });
        if save && self.port != saved_port {
            let hwnd = self.hwnd();
            let result = self
                .port
                .trim()
                .parse::<u16>()
                .map_err(|_| "Введите номер порта".to_owned())
                .and_then(|port| self.model.set_port(port, hwnd).map(|_| port));
            match result {
                Ok(port) => {
                    self.error = None;
                    self.port = port.to_string();
                }
                Err(message) => self.error = Some((Manager::Settings, message)),
            }
        }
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
        separator(ui);
        ui.horizontal(|ui| {
            ui.label("Обновления");
            ui.weak(crate::update::VERSION);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                } else {
                    let label = if self.updater.working() {
                        "Проверка…"
                    } else if self.updater.status == "Установлена последняя версия"
                    {
                        "Актуально"
                    } else {
                        "Проверить"
                    };
                    if ui
                        .add_enabled(
                            !self.updater.working(),
                            Button::new(label).min_size(vec2(100., 26.)),
                        )
                        .on_hover_text("Проверить обновления")
                        .clicked()
                    {
                        self.updater.check();
                    }
                }
                if !self.updater.status.is_empty()
                    && !self.updater.working()
                    && self.updater.status != "Установлена последняя версия"
                {
                    let status = ui.small_button("ⓘ").on_hover_text(&self.updater.status);
                    Popup::menu(&status).show(|ui| {
                        ui.set_max_width(280.);
                        ui.label(&self.updater.status);
                    });
                }
            });
        });
    }

    fn editor_page(&mut self, ui: &mut Ui, height: f32) {
        let hwnd = self.hwnd();
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut close = ui.input(|i| i.key_pressed(Key::Escape));
        ui.label(strong(&editor.name, 16.));
        ui.label(
            RichText::new("Пути к спискам: [списки]/имя.txt.")
                .small()
                .weak(),
        );
        let available = height - if editor.error.is_some() { 74. } else { 40. };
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
            ui.menu_button("Файл", |ui| {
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
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(!self.model.busy, Button::new("Применить"))
                    .clicked()
                {
                    match self.model.save_profile(&editor.key, &editor.json, hwnd) {
                        Ok(()) => close = true,
                        Err(e) => editor.error = Some(format!("Конфигурация не применена: {e}")),
                    }
                }
                if ui.button("Отмена").clicked() {
                    close = true;
                }
            });
        });
        if close {
            self.editor = None;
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
