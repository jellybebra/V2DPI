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
            chrome::reset(ctx);
            self.page = None;
            self.form = None;
            self.prompt = None;
            self.editor = None;
            self.error = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        }
        chrome::apply(ctx, self.tray.hwnd, self.model.settings.theme);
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
            .frame(Frame::new().fill(ctx.style().visuals.panel_fill))
            .show(ctx, |ui| {
                self.management_tabs(ui, page);
                Frame::new()
                    .inner_margin(Margin::symmetric(20, 14))
                    .show(ui, |ui| {
                        if page != Manager::Servers {
                            ui.horizontal(|ui| {
                                if page == Manager::Finder
                                    && icon_button(ui, Icon::Back, "Назад к серверам").clicked()
                                {
                                    self.select_page(Manager::Servers);
                                }
                                ui.heading(strong(page.title(), 25.));
                                if page == Manager::Profiles && self.editor.is_none() {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                !self.model.show_busy(),
                                                toolbar_button(
                                                    Icon::Add,
                                                    "Добавить профиль",
                                                    false,
                                                    None,
                                                ),
                                            )
                                            .clicked()
                                        {
                                            self.add_item(page);
                                        }
                                    });
                                }
                            });
                            ui.add_space(if page == Manager::Settings { 17. } else { 4. });
                        }
                        if matches!(page, Manager::Servers | Manager::Profiles)
                            && self.form.is_none()
                            && self.editor.is_none()
                        {
                            if let Some(message) = self
                                .error
                                .as_ref()
                                .filter(|e| e.0 == page)
                                .map(|e| &e.1)
                                .or(self.model.notice.as_ref())
                            {
                                TopBottomPanel::bottom("catalog-notice")
                                    .frame(Frame::NONE)
                                    .show_separator_line(false)
                                    .show_inside(ui, |ui| {
                                        ui.label(RichText::new(message).small().weak());
                                    });
                            }
                        }
                        match page {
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
            });
        let sheet_width = ctx.content_rect().width() - width - 16.;
        if page == Manager::Servers && self.form.is_some() {
            Modal::new(Id::new("server-sheet"))
                .frame(sheet_frame(&ctx.style()))
                .show(ctx, |ui| {
                    ui.set_width(sheet_width.min(440.) - 32.);
                    self.server_form(ui);
                    if let Some((Manager::Servers, error)) = &self.error {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                });
        }
        if page == Manager::Profiles && self.editor.is_some() {
            Modal::new(Id::new("profile-sheet"))
                .frame(sheet_frame(&ctx.style()))
                .show(ctx, |ui| {
                    ui.set_width(sheet_width.min(720.) - 32.);
                    self.editor_page(ui, (ctx.content_rect().height() - 70.).min(480.));
                });
        }
        self.confirmation(ctx, page);
        self.priority_editor(ctx);
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn management_tabs(&mut self, ui: &mut Ui, page: Manager) {
        TopBottomPanel::top("management-tabs")
            .exact_height(54.)
            .frame(
                Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .inner_margin(Margin::symmetric(14, 0)),
            )
            .show_inside(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.;
                    ui.spacing_mut().button_padding = vec2(12., 4.);
                    let active = if page == Manager::Finder {
                        Manager::Servers
                    } else {
                        page
                    };
                    for tab in [Manager::Servers, Manager::Profiles, Manager::Settings] {
                        let selected = active == tab;
                        let color = if selected {
                            ui.visuals().text_color()
                        } else {
                            ui.visuals().weak_text_color()
                        };
                        let button =
                            Button::selectable(selected, strong(tab.title(), 14.).color(color))
                                .min_size(vec2(0., 30.))
                                .stroke(Stroke::NONE)
                                .corner_radius(7.);
                        if ui.add(button).clicked() {
                            self.select_page(tab);
                        }
                    }
                });
            });
    }

    fn connection_panel(&mut self, ui: &mut Ui) {
        TopBottomPanel::bottom("connection-pickers")
            .frame(Frame::NONE)
            .show_separator_line(false)
            .show_inside(ui, |ui| self.connection_pickers(ui));
        let rect =
            Rect::from_center_size(ui.available_rect_before_wrap().center(), Vec2::splat(144.));
        let response = ui.interact(rect, ui.id().with("power"), Sense::click());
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
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, !self.model.busy, label));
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
        if self.model.show_busy() {
            Spinner::new()
                .size(28.)
                .paint_at(ui, Rect::from_center_size(origin, Vec2::splat(28.)));
        } else {
            draw(ui, Icon::Power, origin, 32., accent);
        }
        if response.has_focus() {
            painter.circle_stroke(center, 72., Stroke::new(2., accent));
        }
        painter.text(
            center + vec2(0., 21.),
            Align2::CENTER_CENTER,
            label,
            FontId::new(13., FontFamily::Name("Semibold".into())),
            ink,
        );
        if response.clicked() && !self.model.busy {
            self.model.toggle(self.hwnd());
        }
    }

    fn connection_pickers(&mut self, ui: &mut Ui) {
        ui.add_enabled_ui(!self.model.show_busy(), |ui| {
            lock_during_switch(ui, self.model.busy);
            ui.spacing_mut().interact_size.y = 28.;
            let surface = ui.visuals().extreme_bg_color;
            let ink = ui.visuals().text_color();
            let field = &mut ui.visuals_mut().widgets.inactive;
            field.weak_bg_fill = surface.lerp_to_gamma(ink, 0.09);
            field.bg_stroke = Stroke::new(1., surface.lerp_to_gamma(ink, 0.26));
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
                let combo = ComboBox::from_id_salt("connection-server")
                    .icon(picker_chevron)
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(RichText::new(name).color(Color32::TRANSPARENT))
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
                            let selected = selected == Some(i);
                            let button = Button::selectable(
                                selected,
                                RichText::new(&server.name).color(Color32::TRANSPARENT),
                            )
                            .truncate()
                            .min_size(vec2(ui.available_width(), 26.));
                            let option = ui.add(button);
                            catalog_name(
                                ui,
                                &server.name,
                                option.rect.shrink2(vec2(ui.spacing().button_padding.x, 0.)),
                                selected,
                                1,
                            );
                            if option.clicked() {
                                choice = Some(Some(i));
                            }
                        }
                    });
                let rect = combo
                    .response
                    .rect
                    .shrink2(vec2(ui.spacing().button_padding.x, 0.));
                catalog_name(
                    ui,
                    name,
                    rect.with_max_x(
                        rect.right() - ui.spacing().icon_width - ui.spacing().icon_spacing,
                    ),
                    false,
                    1,
                );
            });
            ui.add_space(6.);
            selection_caption(ui, "Профиль", self.model.switching_profile());
            let mut key = settings.profile.clone();
            ComboBox::from_id_salt("connection-profile")
                .icon(picker_chevron)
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
        let compact = ui.available_width() < 495.;
        ui.horizontal(|ui| {
            ui.heading(strong("Серверы", 25.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !(self.model.show_busy() || self.model.downloading()),
                        toolbar_button(Icon::Add, "Добавить сервер", compact, None),
                    )
                    .clicked()
                {
                    self.add_item(Manager::Servers);
                }
                if ui
                    .add_enabled(
                        !self.model.busy && !self.model.checking && count > 0,
                        toolbar_button(Icon::Pulse, "Проверить", compact, None),
                    )
                    .clicked()
                {
                    self.model.check_servers(None);
                }
                if ui
                    .add_enabled(
                        count >= 2 && !self.model.show_busy(),
                        toolbar_button(
                            Icon::Priority,
                            "Приоритет",
                            compact,
                            Some("Приоритет автопереключения"),
                        ),
                    )
                    .clicked()
                {
                    let settings = &self.model.settings;
                    self.error = None;
                    self.priority_draft = Some(
                        settings
                            .priority_indices()
                            .into_iter()
                            .map(|i| {
                                let s = &settings.servers[i];
                                PriorityServer {
                                    uri: s.uri.clone(),
                                    name: s.name.clone(),
                                    subscription_host: s
                                        .subscription
                                        .as_deref()
                                        .map(v2dpi_windows_network::subscription_host)
                                        .unwrap_or_default(),
                                }
                            })
                            .collect(),
                    );
                }
            });
        });
        ui.add_space(1.);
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
    fn recommended_profiles(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(strong("Рекомендуемые", 16.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        !self.model.checking_catalog(),
                        Button::new("Обновить").frame(false),
                    )
                    .clicked()
                {
                    self.model.refresh_catalog();
                }
            });
        });
        if let Some(message) = &self.model.catalog_status {
            ui.weak(message);
        }
        let mut choice = None;
        let mut copy = None;
        ui.add_enabled_ui(!self.model.show_busy(), |ui| {
            lock_during_switch(ui, self.model.busy);
            ui.spacing_mut().item_spacing.y = 0.;
            for entry in &self.model.catalog.profiles {
                let key = entry.key();
                let selected = self.model.settings.profile == key;
                ui.push_id(&key, |ui| {
                    let row = ui
                        .allocate_ui_with_layout(
                            vec2(ui.available_width(), 50.),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                let more = icon_button(ui, Icon::More, "Действия с профилем");
                                Popup::menu(&more).show(|ui| {
                                    if ui.button("Создать копию").clicked() {
                                        copy = Some(key.clone());
                                        ui.close();
                                    }
                                });
                                if selected
                                    && !self.model.uses_latest(entry)
                                    && ui.button("Обновить профиль").clicked()
                                {
                                    choice = Some(key.clone());
                                }
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 50.),
                                    Sense::click(),
                                );
                                response.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::SelectableLabel,
                                        ui.is_enabled(),
                                        selected,
                                        entry.name(),
                                    )
                                });
                                hover(ui, &response);
                                catalog_tile(ui, rect, Icon::Profiles, selected);
                                let label = rect.with_min_x(rect.left() + 40.);
                                catalog_name(ui, entry.name(), label, true, 2);
                                if response.clicked() && !selected {
                                    choice = Some(key.clone());
                                }
                            },
                        )
                        .response
                        .rect;
                    ui.painter().hline(
                        row.left() + 40. ..=row.right(),
                        row.bottom(),
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );
                });
            }
        });
        if let Some(key) = choice {
            self.model.choose_profile(&key, self.hwnd());
        }
        if let Some(key) = copy {
            self.error = self
                .model
                .copy_recommended(&key)
                .err()
                .map(|e| (Manager::Profiles, e));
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
            self.recommended_profiles(ui);
            indices.retain(|&i| {
                !self
                    .model
                    .is_recommended(&self.model.settings.profiles[i].key)
            });
            if !indices.is_empty() {
                ui.add_space(10.);
                ui.label(strong("Мои профили", 16.));
            }
        }
        if indices.is_empty() {
            return;
        }
        let settings = &self.model.settings;
        let mut priority_ranks = Vec::new();
        let mut active = None;
        if servers && settings.cascade.enabled {
            let priority = settings.priority_indices();
            active = self
                .model
                .priority_index
                .and_then(|rank| priority.get(rank).copied());
            priority_ranks.resize(priority.len(), 0);
            for (rank, index) in priority.into_iter().enumerate() {
                priority_ranks[index] = rank;
            }
        }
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
                                        if icon_button(ui, Icon::Refresh, "Обновить подписку")
                                            .clicked()
                                        {
                                            self.error = self
                                                .model
                                                .import_subscription(&url)
                                                .err()
                                                .map(|e| (m, e));
                                        }
                                        if ui
                                            .add_enabled_ui(
                                                !self.model.busy && !self.model.checking,
                                                |ui| {
                                                    icon_button(
                                                        ui,
                                                        Icon::Pulse,
                                                        "Проверить серверы подписки",
                                                    )
                                                },
                                            )
                                            .inner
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
                        let row_height = 50.;
                        let (mut r, row_response) = ui.allocate_exact_size(
                            vec2(ui.available_width(), row_height),
                            Sense::hover(),
                        );
                        if servers && self.model.settings.servers[i].subscription.is_some() {
                            draw_group_guide(ui, r);
                            r.min.x += f32::from(GROUP_INDENT);
                        }
                        catalog_tile(
                            ui,
                            r,
                            if servers {
                                Icon::Server
                            } else {
                                Icon::Profiles
                            },
                            selected,
                        );
                        let start = r.right() - (2. * 24. + 6.);
                        let mut name_right = start - 8.;
                        if servers {
                            let mut status = ui.new_child(
                                UiBuilder::new()
                                    .id_salt(("server-status", i))
                                    .max_rect(r.with_min_x(r.left() + 38.).with_max_x(name_right))
                                    .layout(Layout::right_to_left(Align::Center)),
                            );
                            status.spacing_mut().item_spacing.x = 6.;
                            match self.model.probe(i) {
                                Probe::Success(ms) => {
                                    status.label(RichText::new(format!("{ms} мс")).size(12.));
                                }
                                Probe::Checking => {
                                    status
                                        .add(Spinner::new().size(14.))
                                        .on_hover_text("Проверка…");
                                }
                                Probe::Failure(reason) => {
                                    let (bounds, tip) = status
                                        .allocate_exact_size(Vec2::splat(16.), Sense::hover());
                                    let color = status.visuals().warn_fg_color;
                                    draw(&status, Icon::Warning, bounds.center(), 16., color);
                                    tip.on_hover_text(reason);
                                }
                                Probe::None => {}
                            }
                            if let Some(rank) = priority_ranks.get(i) {
                                let role = if *rank == 0 {
                                    "Основной".into()
                                } else {
                                    format!("Резерв {rank}")
                                };
                                status.label(RichText::new(role).size(12.).weak());
                            }
                            name_right = status.available_rect_before_wrap().right();
                        }
                        let name_rect = Rect::from_min_max(
                            pos2(r.left() + 38., r.top()),
                            pos2(name_right, r.bottom()),
                        );
                        let title_rect = if servers {
                            name_rect.with_max_y(r.center().y + 3.)
                        } else {
                            name_rect
                        };
                        catalog_name(ui, &name, title_rect, true, if servers { 1 } else { 2 });
                        if servers {
                            let color = ui.visuals().weak_text_color();
                            if let Ok(endpoint) = v2dpi_windows_network::server_endpoint(
                                &self.model.settings.servers[i].uri,
                            ) {
                                ui.painter().with_clip_rect(name_rect).text(
                                    pos2(name_rect.left(), r.center().y + 1.),
                                    Align2::LEFT_TOP,
                                    endpoint,
                                    FontId::monospace(12.),
                                    color,
                                );
                            }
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
                        accent_button(
                            ui,
                            if subscription {
                                "Загрузить подписку"
                            } else {
                                "Сохранить"
                            },
                        ),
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
                    server_label(ui, name, vec2(ui.available_width(), 24.), false);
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
        let frame = sheet_frame(&ctx.style());
        let content_size = vec2(440., 320.).min(ctx.content_rect().size() - Vec2::splat(16.))
            - frame.total_margin().sum();
        let modal = Modal::new(Id::new("server-priority"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(content_size.x);
                ui.set_height(content_size.y);
                ui.spacing_mut().item_spacing.y = 12.;
                ui.label(strong("Приоритет автопереключения", 14.));
                TopBottomPanel::bottom("priority-actions")
                    .frame(Frame::NONE)
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        if let Some((Manager::Servers, error)) = &self.error {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 24.),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                save = ui
                                    .add_enabled(!self.model.busy, accent_button(ui, "Сохранить"))
                                    .clicked();
                                cancel = ui.button("Отмена").clicked();
                            },
                        );
                    });
                let mut moved = None;
                ui.spacing_mut().item_spacing.y = 0.;
                ScrollArea::vertical()
                    .id_salt("priority-servers")
                    .show(ui, |ui| {
                        for (i, server) in draft.iter().enumerate() {
                            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 24.));
                            let id = ui.make_persistent_id(&server.uri);
                            let row = ui
                                .interact(rect, id, Sense::click_and_drag())
                                .on_hover_cursor(CursorIcon::Grab)
                                .on_hover_text(
                                    "Перетащите строку или измените приоритет клавишами ↑ и ↓.",
                                );
                            row.widget_info(|| {
                                WidgetInfo::labeled(
                                    WidgetType::Button,
                                    ui.is_enabled(),
                                    format!(
                                        "{}. {}. Изменить приоритет: ↑ или ↓",
                                        i + 1,
                                        server.name
                                    ),
                                )
                            });
                            hover(ui, &row);
                            let line = rect.shrink2(vec2(8., 0.));
                            let ink = ui.visuals().weak_text_color();
                            let number = ui.painter().text(
                                line.left_center(),
                                Align2::LEFT_CENTER,
                                (i + 1).to_string(),
                                FontId::monospace(11.),
                                ink,
                            );
                            let host = WidgetText::from(
                                RichText::new(&server.subscription_host)
                                    .size(11.)
                                    .color(ink),
                            )
                            .into_galley(
                                ui,
                                Some(TextWrapMode::Truncate),
                                line.width() * 0.4,
                                TextStyle::Small,
                            );
                            let host_pos = pos2(
                                line.right() - host.size().x,
                                line.center().y - host.size().y / 2.,
                            );
                            let label = line
                                .with_min_x(number.right() + 10.)
                                .with_max_x(host_pos.x - 6.);
                            catalog_name(ui, &server.name, label, false, 1);
                            ui.painter().galley(host_pos, host, ink);
                            if i + 1 < draft.len() {
                                ui.painter().hline(
                                    line.x_range(),
                                    rect.bottom(),
                                    ui.visuals().widgets.noninteractive.bg_stroke,
                                );
                            }

                            if row.clicked() {
                                row.request_focus();
                            }
                            if row.has_focus() {
                                ui.memory_mut(|m| {
                                    m.set_focus_lock_filter(
                                        id,
                                        EventFilter {
                                            vertical_arrows: true,
                                            ..Default::default()
                                        },
                                    )
                                });
                                if ui.input_mut(|input| {
                                    input.consume_key(Modifiers::NONE, Key::ArrowUp)
                                }) && i > 0
                                {
                                    moved = Some((i, i - 1));
                                }
                                if ui.input_mut(|input| {
                                    input.consume_key(Modifiers::NONE, Key::ArrowDown)
                                }) && i + 1 < draft.len()
                                {
                                    moved = Some((i, i + 1));
                                }
                            }
                            row.dnd_set_drag_payload(i);
                            if let Some(source) = row.dnd_hover_payload::<usize>() {
                                let after = ui.input(|input| {
                                    input
                                        .pointer
                                        .hover_pos()
                                        .is_some_and(|p| p.y >= rect.center().y)
                                });
                                let insertion = i + usize::from(after);
                                let destination = insertion - usize::from(*source < insertion);
                                if *source != destination && *source < draft.len() {
                                    let y = if after { rect.bottom() } else { rect.top() };
                                    ui.painter().hline(line.x_range(), y, (2., accent(ui)));
                                    row.scroll_to_me(None);
                                    if row.dnd_release_payload::<usize>().is_some() {
                                        moved = Some((*source, destination));
                                    }
                                }
                            }
                        }
                    });
                if let Some((from, to)) = moved {
                    let server = draft.remove(from);
                    draft.insert(to, server);
                }
            });
        if save {
            let order = draft
                .iter()
                .map(|server| server.uri.clone())
                .collect::<Vec<_>>();
            self.error = self
                .model
                .set_priority(&order)
                .err()
                .map(|e| (Manager::Servers, e));
        }
        if (save && self.error.is_none()) || cancel || modal.should_close() {
            self.priority_draft = None;
        }
    }

    fn settings_page(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 12.;
        ui.label(strong("Оформление", 15.));
        ui.horizontal(|ui| {
            ui.label("Тема");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ink = ui.visuals().text_color();
                let surface = ui.visuals().extreme_bg_color;
                Frame::new()
                    .fill(ui.visuals().selection.bg_fill)
                    .corner_radius(7.)
                    .inner_margin(3)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.;
                        ui.spacing_mut().button_padding = vec2(9., 3.);
                        for (choice, name) in [
                            (AppTheme::Dark, "Тёмная"),
                            (AppTheme::Light, "Светлая"),
                            (AppTheme::System, "Системная"),
                        ] {
                            let selected = self.model.settings.theme == choice;
                            let text = RichText::new(name).size(12.).color(if selected {
                                surface
                            } else {
                                ink
                            });
                            let button = Button::selectable(selected, text)
                                .fill(if selected { ink } else { Color32::TRANSPARENT })
                                .stroke(Stroke::NONE)
                                .corner_radius(5.)
                                .min_size(vec2(0., 25.));
                            let response = ui.add_enabled(!self.model.show_busy(), button);
                            if response.has_focus() {
                                ui.painter().rect_stroke(
                                    response.rect,
                                    5.,
                                    (1.5, accent(ui)),
                                    StrokeKind::Inside,
                                );
                            }
                            if response.clicked() && !self.model.busy {
                                match self.model.set_theme(choice) {
                                    Ok(()) => ui.ctx().set_theme(choice.preference()),
                                    Err(e) => self.error = Some((Manager::Settings, e)),
                                }
                            }
                        }
                    });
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
                    let field_id = ui.make_persistent_id("settings-port");
                    let border = if ui.memory(|m| m.has_focus(field_id)) {
                        Stroke::new(1., accent(ui))
                    } else {
                        ui.visuals().widgets.inactive.bg_stroke
                    };
                    Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .corner_radius(6.)
                        .stroke(border)
                        .inner_margin(Margin::symmetric(7, 1))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(90., 24.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    let edit = ui.add(
                                        TextEdit::singleline(&mut self.port)
                                            .id(field_id)
                                            .font(FontId::monospace(13.))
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
            ui.label(
                RichText::new(crate::update::VERSION)
                    .monospace()
                    .small()
                    .weak(),
            );
            if !self.updater.status.is_empty()
                && !self.updater.working()
                && self.updater.status != "Установлена последняя версия"
                && !self.updater.status.starts_with("Доступна версия ")
            {
                let status = icon_button(ui, Icon::Info, &self.updater.status);
                Popup::menu(&status).show(|ui| {
                    ui.set_max_width(280.);
                    ui.add(Label::new(&self.updater.status).selectable(true).wrap());
                });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(version) = self.updater.available() {
                    if ui
                        .add_enabled(
                            !self.updater.working(),
                            Button::new(if self.updater.downloading {
                                "Загрузка…".to_owned()
                            } else {
                                format!("Обновить до {version}")
                            }),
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
        let available = height - if editor.error.is_some() { 130. } else { 100. };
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
                    .add_enabled(!self.model.busy, accent_button(ui, "Применить"))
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
