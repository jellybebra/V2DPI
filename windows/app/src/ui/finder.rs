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
    fn start(&mut self, model: &mut Model) -> Result<(), String> {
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
            if ui
                .add_enabled(
                    running || self.options.sources.active().next().is_some(),
                    Button::new(if running { "■" } else { "▶" }),
                )
                .on_hover_text(if running {
                    "Остановить поиск"
                } else {
                    "Начать поиск"
                })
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
            open_options = ui.button("⚙").on_hover_text("Параметры поиска").clicked();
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
        ui.add_enabled_ui(!running, |ui| {
            let height = (ui.available_height() - 70.).max(60.);
            ScrollArea::vertical()
                .id_salt("finder-options")
                .max_height(height)
                .show(ui, |ui| {
                    self.sources(ui, 180.);
                    ui.add_space(6.);
                    ui.separator();
                    self.subscription(ui);
                });
            ui.add_space(6.);
            ui.separator();
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 26.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if ui.button("Сохранить").clicked() {
                        self.message = match model.save_finder(&self.options) {
                            Ok(()) => "Настройки сохранены".into(),
                            Err(e) => e,
                        };
                    }
                },
            );
        });
        if running {
            ui.weak("Остановите поиск, чтобы изменить настройки.");
        }
        self.messages(ui);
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
        ui.strong("Подписки и VLESS-ссылки");
        Frame::group(ui.style()).show(ui, |ui| {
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
        ui.weak("Одна ссылка на строку. Чтобы отключить ссылку, поставьте # в начале строки.");
        ui.add_space(6.);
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
        let progress = format!("Проверено {} из {}", r.tested, r.candidates);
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
                if !r.phase.is_empty() {
                    ui.weak(&progress);
                }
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
        ui.weak(progress);
        for server in &r.servers {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 176.).max(80.);
                ui.allocate_ui_with_layout(vec2(width, 38.), Layout::top_down(Align::Min), |ui| {
                    ui.add(Label::new(RichText::new(&server.name).strong()).truncate());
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
                    ui.weak(detail);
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
