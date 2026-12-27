use super::*;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};
use widgets::Icon;

const MAX_JSON: u64 = 2 * 1024 * 1024;

fn profile_routes(
    ui: &mut Ui,
    routes: &mut v2dpi_update::routes::Routes,
    can_vless: bool,
    telegram_auto: Option<&str>,
) {
    use v2dpi_update::routes::{
        ForeignExit, Other, Service, Telegram, TelegramFallback, TrafficRoute,
    };
    if !can_vless {
        ui.label("Для VLESS добавьте или выберите сервер.");
    }
    let mut chatgpt = routes.chatgpt.unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        ui.label("ChatGPT");
        ui.add_enabled_ui(can_vless, |ui| {
            ui.selectable_value(&mut chatgpt, ForeignExit::Vless, "VLESS");
        });
        ui.selectable_value(&mut chatgpt, ForeignExit::Proton, "Proton VPN");
    });
    if routes.chatgpt.is_some() || chatgpt == ForeignExit::Proton {
        routes.chatgpt = Some(chatgpt);
    }
    for (label, service) in [
        ("YouTube", &mut routes.youtube),
        ("Discord", &mut routes.discord),
        ("Instagram", &mut routes.meta),
        ("X (Twitter)", &mut routes.twitter),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.selectable_value(service, Service::Zapret, "zapret");
            ui.selectable_value(service, Service::Warp, "WARP");
            ui.add_enabled_ui(can_vless, |ui| {
                ui.selectable_value(service, Service::Vless, "VLESS");
            });
            ui.selectable_value(service, Service::Proton, "Proton VPN");
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Telegram");
        ui.selectable_value(&mut routes.telegram, Telegram::Ws, "WebSocket");
        ui.selectable_value(&mut routes.telegram, Telegram::Warp, "WARP");
        ui.add_enabled_ui(can_vless, |ui| {
            ui.selectable_value(&mut routes.telegram, Telegram::Vless, "VLESS");
        });
        ui.selectable_value(&mut routes.telegram, Telegram::Proton, "Proton VPN");
    });
    if routes.telegram == Telegram::Ws {
        let automatic = match telegram_auto {
            Some("direct") => "Напрямую",
            Some("warp") => "WARP",
            Some("vless") => "VLESS",
            Some("dpi") => "zapret",
            _ => "Без резерва",
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Резерв Telegram");
            let choice = &mut routes.telegram_fallback;
            ui.add_enabled_ui(can_vless || telegram_auto != Some("vless"), |ui| {
                ui.selectable_value(choice, None, format!("Авто · {automatic}"));
            });
            ui.selectable_value(choice, Some(TelegramFallback::Direct), "Напрямую");
            ui.selectable_value(choice, Some(TelegramFallback::Warp), "WARP");
            ui.add_enabled_ui(can_vless, |ui| {
                ui.selectable_value(choice, Some(TelegramFallback::Vless), "VLESS");
            });
        });
    }
    ui.label("Ресурсы, заблокированные РКН");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut routes.other, Other::Zapret, "zapret");
        ui.selectable_value(&mut routes.other, Other::MixedWarp, "zapret + WARP");
        ui.selectable_value(&mut routes.other, Other::Warp, "WARP");
        ui.add_enabled_ui(can_vless, |ui| {
            ui.selectable_value(&mut routes.other, Other::Mixed, "zapret + VLESS");
            ui.selectable_value(&mut routes.other, Other::Vless, "VLESS");
        });
        ui.selectable_value(&mut routes.other, Other::MixedProton, "zapret + Proton VPN");
        ui.selectable_value(&mut routes.other, Other::Proton, "Proton VPN");
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Ресурсы, требующие зарубежный IP");
        ui.add_enabled_ui(can_vless, |ui| {
            ui.selectable_value(&mut routes.foreign, ForeignExit::Vless, "VLESS");
        });
        ui.selectable_value(&mut routes.foreign, ForeignExit::Proton, "Proton VPN");
    });
    ui.weak("Claude, Gemini, Notion и другие");
    for (label, route) in [
        ("Трафик РФ", &mut routes.ru),
        ("Остальной трафик", &mut routes.remaining),
    ] {
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.selectable_value(route, TrafficRoute::Direct, "Напрямую");
            ui.selectable_value(route, TrafficRoute::Warp, "WARP");
            ui.add_enabled_ui(can_vless, |ui| {
                ui.selectable_value(route, TrafficRoute::Vless, "VLESS");
            });
            ui.selectable_value(route, TrafficRoute::Proton, "Proton VPN");
        });
    }
}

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
        self.poll(ctx);
        if self.page.is_none()
            || ctx.input(|i| i.viewport().close_requested())
            || ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::W))
        {
            self.page = None;
            self.form = None;
            self.prompt = None;
            self.profile_import = None;
            self.error = None;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.request_repaint_of(ViewportId::ROOT);
            return;
        }
        self.receive_profile(ctx);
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
                if self.updater.download_failed {
                    ui.colored_label(ui.visuals().error_fg_color, &self.updater.status);
                }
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
                                if page == Manager::Profiles && self.profile_import.is_none() {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add_enabled(
                                                !self.model.show_busy(),
                                                toolbar_button(Icon::Add, "Добавить", false, None),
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
                            && self.profile_import.is_none()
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
                                TopBottomPanel::bottom("settings-version")
                                    .frame(Frame::NONE)
                                    .show_separator_line(false)
                                    .show_inside(ui, |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.weak(format!("Версия {}", self.updater.version()));
                                        });
                                    });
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
        if page == Manager::Profiles && self.profile_import.is_some() {
            Modal::new(Id::new("profile-sheet"))
                .frame(sheet_frame(&ctx.style()))
                .show(ctx, |ui| {
                    ui.set_width(sheet_width.min(440.) - 32.);
                    self.profile_import_dialog(ui);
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
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.app_update_control(ui);
                    });
                });
            });
    }

    fn app_update_control(&mut self, ui: &mut Ui) {
        let Some(version) = self.updater.available() else {
            return;
        };
        if self.updater.downloading {
            if let Some((received, total)) = self.updater.progress().filter(|(r, t)| r < t) {
                ui.add(
                    ProgressBar::new(received as f32 / total as f32)
                        .desired_width(62.)
                        .show_percentage(),
                )
                .on_hover_text(&self.updater.status);
            } else {
                ui.add(Spinner::new().size(16.))
                    .on_hover_text(&self.updater.status);
            }
            return;
        }
        let title = format!("Обновить V2DPI до {version}");
        let button = ui
            .add_enabled_ui(!self.updater.working(), |ui| {
                icon_button(ui, Icon::Download, &title)
            })
            .inner;
        let dot = button.rect.right_top() + vec2(-3., 3.);
        ui.painter()
            .circle_filled(dot, 3., ui.visuals().hyperlink_color);
        if button.clicked() {
            self.updater.download();
        }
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
        let waiting_for_server = on
            && self.model.settings.cascade.enabled
            && self.model.priority_index.is_none()
            && self.model.settings.needs_vless().unwrap_or(true);
        let label = if self.model.recovering {
            "Отменить"
        } else if self.model.show_busy() {
            "Подождите…"
        } else if on {
            "Отключить"
        } else {
            "Подключить"
        };
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, self.model.can_toggle(), label)
        });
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
        if self.model.show_busy() || waiting_for_server {
            Spinner::new()
                .size(28.)
                .paint_at(ui, Rect::from_center_size(origin, Vec2::splat(28.)));
        } else {
            draw(ui, Icon::Power, origin, 32., accent);
        }
        if response.has_focus() {
            painter.circle_stroke(center, 72., Stroke::new(2.0_f32, accent));
        }
        painter.text(
            center + vec2(0., 21.),
            Align2::CENTER_CENTER,
            label,
            FontId::new(13., FontFamily::Name("Semibold".into())),
            ink,
        );
        if self.model.recovering || waiting_for_server {
            painter.text(
                center + vec2(0., 44.),
                Align2::CENTER_CENTER,
                if self.model.recovering {
                    "Восстановление сети"
                } else {
                    "Ожидание сервера"
                },
                FontId::proportional(11.),
                ink,
            );
        }
        if response.clicked() && self.model.can_toggle() {
            self.model.toggle();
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
            field.bg_stroke = Stroke::new(1.0_f32, surface.lerp_to_gamma(ink, 0.26));
            let settings = &self.model.settings;
            let selected = settings.selected.filter(|_| !settings.cascade.enabled);
            let name = if settings.cascade.enabled {
                "Автопереключение"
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
                                Button::selectable(settings.cascade.enabled, "Автопереключение"),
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
                .selected_text(settings.current_profile().map_or(
                    "Выбрать профиль",
                    |p| {
                        if self.model.is_recommended(&p.key) {
                            "Встроенный профиль"
                        } else {
                            &p.name
                        }
                    },
                ))
                .show_ui(ui, |ui| {
                    for (id, name) in self.model.profile_choices() {
                        ui.selectable_value(&mut key, id, name);
                    }
                });
            if key != settings.profile {
                self.model.choose_profile(&key);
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
        let compact = ui.available_width() < 610.;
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
                    self.model.check_servers(|_| true);
                }
                if ui
                    .add_enabled(
                        count >= 2 && !self.model.show_busy(),
                        toolbar_button(Icon::Priority, "Порядок автопереключения", compact, None),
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
        self.profile_import = Some(ProfileImport::default());
    }

    fn receive_profile(&mut self, ctx: &Context) {
        if self.page != Some(Manager::Profiles)
            || self.prompt.is_some()
            || self.model.busy
            || Popup::is_any_open(ctx)
            || self.priority_draft.is_some()
        {
            return;
        }
        let source = ctx.input_mut(|input| {
            if let Some(path) = input.raw.dropped_files.first().and_then(|f| f.path.clone()) {
                input.raw.dropped_files.clear();
                return Some(read_json(&path));
            }
            let at = input.events.iter().position(|e| {
                matches!(e, egui::Event::Paste(text)
                if self.profile_import.is_some() || text.trim_start().starts_with('{'))
            })?;
            match input.events.remove(at) {
                egui::Event::Paste(text) => Some(Ok(text)),
                _ => None,
            }
        });
        if let Some(source) = source {
            self.profile_import
                .get_or_insert_with(Default::default)
                .load(source);
        }
    }

    fn recommended_profiles(&mut self, ui: &mut Ui) {
        if self.model.catalog_update_available()
            && ui
                .add_enabled(
                    !self.model.checking_catalog() && !self.model.busy,
                    catalog_update_row,
                )
                .clicked()
        {
            self.model.request_catalog(CatalogRequest::Apply);
        }
        if let Some(message) = &self.model.catalog_error {
            ui.weak(message);
        }
        let mut choice = None;
        let mut copy = None;
        ui.add_enabled_ui(!self.model.show_busy(), |ui| {
            lock_during_switch(ui, self.model.busy);
            ui.spacing_mut().item_spacing.y = 0.;
            {
                let entry = &self.model.built_in.entry;
                let key = entry.key();
                let selected = self.model.settings.profile == key;
                ui.push_id(&key, |ui| {
                    let row = ui
                        .allocate_ui_with_layout(
                            vec2(ui.available_width(), 50.),
                            Layout::right_to_left(Align::Center),
                            |ui| {
                                if selected {
                                    highlight_catalog_row(ui, ui.max_rect());
                                }
                                let more = icon_button(ui, Icon::More, "Действия с профилем");
                                Popup::menu(&more).show(|ui| {
                                    if ui.button("Экспортировать файл…").clicked()
                                    {
                                        self.error = self
                                            .model
                                            .built_in_document()
                                            .and_then(|doc| {
                                                export_json(entry.name(), &doc.to_string())
                                            })
                                            .err()
                                            .map(|e| (Manager::Profiles, e));
                                        ui.close();
                                    }
                                    if ui.button("Создать копию").clicked() {
                                        copy = Some(key.clone());
                                        ui.close();
                                    }
                                });
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 50.),
                                    Sense::click(),
                                );
                                response.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::SelectableLabel,
                                        ui.is_enabled(),
                                        selected,
                                        "Встроенный профиль",
                                    )
                                });
                                hover(ui, &response);
                                catalog_tile(ui, rect, Icon::Profiles);
                                let label = rect.with_min_x(rect.left() + 40.);
                                catalog_name(ui, "Встроенный профиль", label, true, 2);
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
        let mut routes = self.model.built_in.routes.clone();
        let mut wireguard = None;
        ui.add_enabled_ui(
            !self.model.busy && self.model.settings.profile == self.model.built_in.entry.key(),
            |ui| {
                profile_routes(
                    ui,
                    &mut routes,
                    self.model.settings.cascade.enabled || self.model.settings.selected.is_some(),
                    self.model.built_in.telegram_auto.as_deref(),
                );
                if ui.button("Загрузить .conf Proton VPN").clicked() {
                    if let Some(file) = rfd::FileDialog::new()
                        .add_filter("Proton VPN", &["conf"])
                        .pick_file()
                    {
                        match File::open(file).and_then(|f| {
                            let mut text = String::new();
                            f.take(16385).read_to_string(&mut text)?;
                            Ok(text)
                        }) {
                            Ok(text) if !text.is_empty() => {
                                wireguard = Some(text);
                            }
                            _ => {
                                self.error = Some((
                                    Manager::Profiles,
                                    "Не удалось прочитать файл Proton VPN".into(),
                                ))
                            }
                        }
                    }
                }
            },
        );
        if routes != self.model.built_in.routes || wireguard.is_some() {
            self.error = self
                .model
                .configure_profile(routes, wireguard)
                .err()
                .map(|e| (Manager::Profiles, e));
        }
        if let Some(key) = choice {
            self.model.choose_profile(&key);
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
        if servers {
            let empty = self
                .model
                .settings
                .servers
                .iter()
                .all(|s| s.subscription.is_some());
            let expanded = group_header(
                ui,
                ui.make_persistent_id("manual-servers"),
                "Мои серверы",
                |ui| {
                    if ui
                        .add_enabled_ui(!empty && !self.model.busy && !self.model.checking, |ui| {
                            icon_button(ui, Icon::Pulse, "Проверить мои серверы")
                        })
                        .inner
                        .clicked()
                    {
                        self.model.check_servers(|s| s.subscription.is_none());
                    }
                },
            );
            if !expanded {
                indices.retain(|&i| self.model.settings.servers[i].subscription.is_some());
            } else if empty {
                ui.label("Пока нет добавленных серверов");
            }
        } else {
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
                    && (servers || self.profile_import.is_none()),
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
                                        if self.model.refreshing_subscription()
                                            == Some(url.as_str())
                                        {
                                            ui.add_sized([24., 24.], Spinner::new().size(16.))
                                                .on_hover_text("Обновление подписки…");
                                        } else {
                                            let (icon, label) = if self
                                                .model
                                                .subscription_checks_until
                                                .contains_key(&url)
                                            {
                                                (Icon::Check, "Подписка обновлена")
                                            } else {
                                                (Icon::Refresh, "Обновить подписку")
                                            };
                                            if icon_button(ui, icon, label).clicked() {
                                                self.error = self
                                                    .model
                                                    .import_subscription(&url)
                                                    .err()
                                                    .map(|e| (m, e));
                                            }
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
                                            self.model.check_servers(|s| {
                                                s.subscription.as_ref() == Some(&url)
                                            });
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
                        if selected {
                            highlight_catalog_row(ui, r);
                        }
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
                        );
                        let start = r.right() - if servers { 54. } else { 24. };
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
                                self.model.choose_profile(&key);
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
                        if servers
                            && icon_button(&mut row, Icon::Edit, "Редактировать сервер").clicked()
                        {
                            self.error = None;
                            self.form = Some(ServerForm {
                                index: Some(i),
                                name: name.clone(),
                                link: String::new(),
                            });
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
                                if ui.button("Заменить из файла…").clicked() {
                                    self.profile_import = Some(ProfileImport {
                                        target: Some((key.clone(), name.clone())),
                                        ..Default::default()
                                    });
                                    ui.close();
                                }
                                if ui.button("Экспортировать файл…").clicked() {
                                    self.error = self
                                        .model
                                        .profile_json(&key)
                                        .and_then(|json| export_json(&name, &json))
                                        .err()
                                        .map(|e| (m, e));
                                    ui.close();
                                }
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
                                    && self.model.enabled
                                    && !self.model.settings.cascade.enabled
                                    && self.model.settings.uses_server(i)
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
                ui.label(strong("Порядок автопереключения", 14.));
                ui.weak("Этот порядок действует только в режиме «Автопереключение». Если текущий сервер перестанет отвечать, V2DPI переключится на первый доступный сервер в списке.");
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
        ui.horizontal(|ui| {
            ui.set_min_height(32.);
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
            ui.set_min_height(32.);
            ui.label("Локальный порт");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!self.model.show_busy(), |ui| {
                    lock_during_switch(ui, self.model.busy);
                    let field_id = ui.make_persistent_id("settings-port");
                    let border = if ui.memory(|m| m.has_focus(field_id)) {
                        Stroke::new(1.0_f32, accent(ui))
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
    }

    fn profile_import_dialog(&mut self, ui: &mut Ui) {
        let hwnd = self.hwnd();
        let Some(import) = &mut self.profile_import else {
            return;
        };
        let mut close = ui.input(|i| i.key_pressed(Key::Escape));
        let title = import
            .target
            .as_ref()
            .map(|(_, name)| format!("Заменить «{name}»"))
            .unwrap_or_else(|| "Добавить профиль".into());
        ui.label(strong(&title, 16.));
        let file_button = if import.document.is_some() {
            "Другой файл…"
        } else {
            "Выбрать файл…"
        };
        if ui.button(file_button).clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
            {
                import.load(read_json(&path));
            }
        }
        if let Some(doc) = &import.document {
            let source_name = doc["name"].as_str().unwrap_or_default();
            let name = import
                .target
                .as_ref()
                .map(|(_, name)| name.clone())
                .unwrap_or_else(|| self.model.settings.unique_name(source_name, false));
            ui.label(source_name);
            if name != source_name {
                ui.weak(format!("Будет сохранён как «{name}»."));
            }
            let key = import.target.as_ref().map_or("", |(key, _)| key.as_str());
            if !key.is_empty() && self.model.enabled && key == self.model.settings.profile {
                ui.weak("После замены V2DPI переподключится с этим профилем.");
            }
            let submit = if key.is_empty() {
                "Добавить"
            } else {
                "Заменить"
            };
            if ui
                .add_enabled(!self.model.busy, accent_button(ui, submit))
                .clicked()
            {
                let mut document = doc.clone();
                document["name"] = name.into();
                match self.model.save_profile(key, &document.to_string(), hwnd) {
                    Ok(()) => close = true,
                    Err(error) => import.error = Some(error),
                }
            }
        } else {
            ui.weak("Перетащите JSON сюда или нажмите Ctrl+V.");
        }
        if let Some(error) = &import.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if ui.button("Отмена").clicked() || close {
            self.profile_import = None;
        }
    }
}

impl ProfileImport {
    fn load(&mut self, source: Result<String, String>) {
        let parsed = source.and_then(|text| {
            if text.len() as u64 > MAX_JSON {
                return Err("Размер профиля превышает 2 МиБ".into());
            }
            let text = text.trim().trim_start_matches('\u{feff}');
            let doc: serde_json::Value =
                serde_json::from_str(text).map_err(|_| "Не удалось прочитать JSON профиля.")?;
            if !doc["name"].as_str().is_some_and(|s| !s.trim().is_empty())
                || !doc["routing"].is_object()
                || !doc["dns"].is_object()
                || !doc["dpiArguments"].is_array()
            {
                return Err("Выберите JSON-файл профиля V2DPI.".into());
            }
            Ok(doc)
        });
        match parsed {
            Ok(document) => {
                self.document = Some(document);
                self.error = None;
            }
            Err(error) => {
                self.document = None;
                self.error = Some(error);
            }
        }
    }
}

fn export_json(name: &str, json: &str) -> Result<(), String> {
    let name = name.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
    if let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{name}.json"))
        .add_filter("JSON", &["json"])
        .save_file()
    {
        write_json(&path, json)?;
    }
    Ok(())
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

pub(super) fn is_subscription(link: &str) -> bool {
    link.trim()
        .split_once("://")
        .is_some_and(|(s, _)| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))
}
