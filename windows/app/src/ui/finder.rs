use super::*;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use v2dpi_finder::{Report, Settings};

struct Search {
    child: Child,
    events: Receiver<Report>,
}
impl Drop for Search {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Search {
    fn start(settings: &Settings) -> Result<Self, String> {
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .arg("--find-servers")
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let output = child
            .stdout
            .take()
            .ok_or("Не удалось открыть результаты поиска")?;
        let (send, events) = mpsc::channel();
        let mut job = Self { child, events };
        let stdin = job
            .child
            .stdin
            .as_mut()
            .ok_or("Не удалось передать настройки")?;
        serde_json::to_writer(&mut *stdin, settings).map_err(|e| e.to_string())?;
        stdin.write_all(b"\n").map_err(|e| e.to_string())?;
        std::thread::Builder::new()
            .name("V2DPI server discovery".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    let Ok(report) = serde_json::from_str(&line) else {
                        break;
                    };
                    if send.send(report).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(job)
    }
}

fn result_detail(server: &v2dpi_finder::Server) -> String {
    let mut detail = format!(
        "{} · {} · {} мс",
        server.country, server.exit_ip, server.latency_ms
    );
    if let Some(speed) = server.download_mbps {
        detail.push_str(&format!(" · ↓ {speed:.1} Мбит/с"));
    }
    if let Some(speed) = server.upload_mbps {
        detail.push_str(&format!(" · ↑ {speed:.1} Мбит/с"));
    }
    detail
}

pub(super) struct Finder {
    options: Settings,
    report: Report,
    job: Option<Search>,
    message: String,
}
impl Finder {
    pub fn new(options: Settings) -> Self {
        Self {
            options,
            report: Report::default(),
            job: None,
            message: String::new(),
        }
    }
    pub fn stop(&mut self) {
        if self.job.take().is_some() {
            self.report.phase = "Поиск остановлен".into();
            self.report.done = true;
        }
    }
    pub fn poll(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        loop {
            match job.events.try_recv() {
                Ok(next) => self.report = next,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.report.done {
                        self.message = "Процесс поиска завершился до получения результата".into();
                    }
                    self.job = None;
                    return;
                }
            }
        }
    }
    pub(super) fn snapshot(&self, model: &Model) -> serde_json::Value {
        let mut saved = std::collections::HashSet::new();
        if !self.report.servers.is_empty() {
            saved.extend(
                model
                    .settings
                    .servers
                    .iter()
                    .filter_map(|s| v2dpi_windows_network::server_identity(&s.uri).ok()),
            );
        }
        let results: Vec<_> = self.report.servers.iter().map(|s| serde_json::json!({
            "id": super::desktop::server_id(&s.uri), "name": s.name, "detail": result_detail(s),
            "saved": v2dpi_windows_network::server_identity(&s.uri).is_ok_and(|key| saved.contains(&key))
        })).collect();
        serde_json::json!({
            "running": self.job.is_some(), "phase": self.report.phase,
            "hasSources": model.settings.finder.sources.active().next().is_some(),
            "tested": self.report.tested, "candidates": self.report.candidates,
            "found": self.report.servers.len(), "results": results,
            "message": ([&self.report.error, &self.message, &self.report.publication]
                .into_iter().find(|msg| !msg.is_empty()))
        })
    }

    pub(super) fn result(&self, id: &str) -> Result<&v2dpi_finder::Server, String> {
        self.report
            .servers
            .iter()
            .find(|s| super::desktop::server_id(&s.uri) == id)
            .ok_or_else(|| "Результаты поиска изменились".into())
    }

    pub(super) fn save_options(
        &mut self,
        model: &mut Model,
        options: Settings,
    ) -> Result<(), String> {
        if self.job.is_some() {
            return Err("Остановите поиск, чтобы изменить настройки".into());
        }
        model.save_finder(&options)?;
        self.options = options;
        Ok(())
    }

    pub(super) fn subscription_link(options: &Settings) -> Result<String, String> {
        if !options.publish {
            return Err("Публикация подписки отключена".into());
        }
        options.validate().map_err(|e| e.to_string())?;
        Ok(format!(
            "{}/s/{}",
            options.worker.trim().trim_end_matches('/'),
            options.read_token
        ))
    }

    pub(super) fn start(&mut self, model: &mut Model) -> Result<(), String> {
        if self.job.is_some() {
            return Err("Поиск уже выполняется".into());
        }
        self.options.validate_search().map_err(|e| e.to_string())?;
        model.save_finder(&self.options)?;
        self.job = Some(Search::start(&self.options)?);
        self.report = Report {
            phase: "Загрузка источников…".into(),
            ..Default::default()
        };
        self.message.clear();
        Ok(())
    }
    pub fn show_results(&mut self, ui: &mut Ui, model: &mut Model) -> bool {
        let running = self.job.is_some();
        let mut open_options = false;
        let id = ui.make_persistent_id("free-servers");
        let mut started = false;
        let mut expanded = group_header(ui, id, "Бесплатные серверы", |ui| {
            let (icon, label) = if running {
                (widgets::Icon::Stop, "Остановить поиск")
            } else {
                (widgets::Icon::Play, "Начать поиск")
            };
            if ui
                .add_enabled_ui(
                    running || self.options.sources.active().next().is_some(),
                    |ui| icon_button(ui, icon, label),
                )
                .inner
                .clicked()
            {
                if running {
                    self.stop()
                } else if let Err(e) = self.start(model) {
                    self.message = e;
                } else {
                    started = true;
                }
            }
            open_options = icon_button(ui, widgets::Icon::Sliders, "Параметры поиска").clicked();
        });
        if started {
            expanded = true;
            ui.data_mut(|d| d.insert_temp(id, true));
        }
        if expanded {
            let group = Frame::new()
                .inner_margin(Margin {
                    left: GROUP_INDENT,
                    ..Margin::ZERO
                })
                .show(ui, |ui| {
                    self.results(ui, model);
                    self.messages(ui);
                });
            draw_group_guide(ui, group.response.rect);
        }
        open_options
    }

    pub fn show_options(&mut self, ui: &mut Ui, model: &mut Model) {
        let running = self.job.is_some();
        TopBottomPanel::bottom("finder-save")
            .frame(Frame::new().inner_margin(Margin {
                top: 12,
                ..Margin::ZERO
            }))
            .show_separator_line(false)
            .show_inside(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 28.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if ui.add_enabled(!running, Button::new("Сохранить")).clicked() {
                            self.message = match model.save_finder(&self.options) {
                                Ok(()) => "Настройки сохранены".into(),
                                Err(e) => e,
                            };
                        }
                        if running {
                            ui.small("Остановите поиск, чтобы изменить настройки.");
                        }
                    },
                );
            });
        ScrollArea::vertical()
            .id_salt("finder-options")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.;
                ui.add_enabled_ui(!running, |ui| {
                    self.sources(ui, 180.);
                    separator(ui);
                    self.subscription(ui);
                });
                self.messages(ui);
            });
    }

    fn messages(&self, ui: &mut Ui) {
        for msg in [&self.message, &self.report.error, &self.report.publication] {
            if !msg.is_empty() {
                ui.add_space(4.);
                ui.weak(msg);
            }
        }
    }
    fn sources(&mut self, ui: &mut Ui, height: f32) {
        ui.label(strong("Подписки и VLESS-ссылки", 15.));
        let source_box = Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .stroke(ui.visuals().widgets.inactive.bg_stroke)
            .inner_margin(6)
            .corner_radius(6.);
        source_box.show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("finder-source-text")
                .max_height(height)
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    let editor = TextEdit::multiline(&mut self.options.sources.source_text)
                        .font(TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .min_size(vec2(ui.available_width(), height))
                        .frame(false);
                    if ui.add(editor).changed() {
                        self.message.clear();
                    }
                });
        });
        ui.label(
            RichText::new(
                "Одна ссылка на строку. Чтобы отключить ссылку, поставьте # в начале строки.",
            )
            .small()
            .weak(),
        );
        ui.add(
            TextEdit::singleline(&mut self.options.countries)
                .desired_width(f32::INFINITY)
                .hint_text("Страны выхода, например DE, NL (пусто — любые)"),
        );
        Self::search_checkbox(
            ui,
            &mut self.options.require_udp,
            "Проверять UDP",
            "Для голосовых звонков.",
        );
        ui.checkbox(&mut self.options.speed_test, "Замер скорости");
        Self::search_checkbox(
            ui,
            &mut self.options.continuous,
            "Непрерывный поиск",
            "Серверы перепроверяются до остановки поиска. Источники обновляются каждые 15 минут.",
        );
    }

    fn search_checkbox(ui: &mut Ui, checked: &mut bool, title: &str, detail: &str) {
        let mut label = egui::text::LayoutJob::default();
        RichText::new(title).append_to(&mut label, ui.style(), Default::default(), Align::Center);
        RichText::new(format!("\n{detail}"))
            .small()
            .weak()
            .append_to(&mut label, ui.style(), Default::default(), Align::Center);
        ui.checkbox(checked, label);
    }
    fn subscription(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.options.publish, "Публикация в Cloudflare");
        if !self.options.publish {
            return;
        }
        ui.add(
            TextEdit::singleline(&mut self.options.worker)
                .hint_text("HTTPS-адрес Worker")
                .desired_width(f32::INFINITY),
        );
        ui.add(
            TextEdit::singleline(&mut self.options.write_token)
                .password(true)
                .hint_text("Ключ записи")
                .desired_width(f32::INFINITY),
        );
        ui.add(
            TextEdit::singleline(&mut self.options.read_token)
                .password(true)
                .hint_text("Ключ чтения")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            ui.label("Хранилище Worker");
            ui.selectable_value(&mut self.options.r2, false, "Workers KV");
            ui.selectable_value(&mut self.options.r2, true, "R2");
        });
        if ui
            .add_enabled(
                self.options.read_token.len() == 43 && self.options.worker.starts_with("https://"),
                Button::new("Скопировать ссылку подписки"),
            )
            .clicked()
        {
            ui.ctx().copy_text(format!(
                "{}/s/{}",
                self.options.worker.trim().trim_end_matches('/'),
                self.options.read_token
            ));
        }
    }
    fn results(&mut self, ui: &mut Ui, model: &mut Model) {
        let r = &self.report;
        if r.servers.is_empty() {
            ui.add_space(6.);
            ui.vertical(|ui| {
                if self.job.is_some() {
                    ui.spinner();
                }
                ui.weak(if r.phase.is_empty() {
                    "Нет результатов поиска"
                } else {
                    &r.phase
                });
                if !r.last_failure.is_empty() {
                    ui.small(&r.last_failure);
                }
                if r.sources_failed > 0 {
                    ui.small(format!(
                        "Недоступных или пустых источников: {}",
                        r.sources_failed
                    ));
                }
            });
            return;
        }
        if !r.phase.is_empty() {
            ui.weak(&r.phase);
        }
        for server in &r.servers {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 176.).max(80.);
                ui.allocate_ui_with_layout(vec2(width, 38.), Layout::top_down(Align::Min), |ui| {
                    server_label(
                        ui,
                        &server.name,
                        vec2(width, ui.text_style_height(&TextStyle::Body)),
                        true,
                    );
                    ui.weak(result_detail(server));
                });
                let key = v2dpi_windows_network::server_identity(&server.uri).ok();
                let added = key.is_some()
                    && model
                        .settings
                        .servers
                        .iter()
                        .any(|s| v2dpi_windows_network::server_identity(&s.uri).ok() == key);
                if ui
                    .add_enabled(
                        !added && !model.busy,
                        Button::new(if added {
                            "Добавлен"
                        } else {
                            "Добавить"
                        }),
                    )
                    .clicked()
                {
                    self.message = model
                        .save_server(None, &server.name, &server.uri)
                        .err()
                        .unwrap_or_default();
                }
                if ui
                    .small_button("Копировать")
                    .on_hover_text("Скопировать VLESS-ссылку")
                    .clicked()
                {
                    ui.ctx().copy_text(server.uri.clone());
                }
            });
            ui.separator();
        }
    }
}
