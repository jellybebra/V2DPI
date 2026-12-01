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
    pub visible: bool,
    options: Settings,
    report: Report,
    job: Option<Search>,
    message: String,
    tab: usize,
}
impl Finder {
    pub fn new(options: Settings) -> Self {
        Self {
            visible: false,
            options,
            report: Report::default(),
            job: None,
            message: String::new(),
            tab: 0,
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
        self.tab = 0;
        Ok(())
    }
    pub fn show(&mut self, ui: &mut Ui, model: &mut Model) {
        let running = self.job.is_some();
        ui.horizontal(|ui| {
            for (i, text) in ["Серверы", "Источники", "Подписка"].into_iter().enumerate()
            {
                ui.selectable_value(&mut self.tab, i, text);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        running || self.options.sources.active().next().is_some(),
                        Button::new(if running {
                            "Остановить"
                        } else {
                            "Начать поиск"
                        }),
                    )
                    .clicked()
                {
                    if running {
                        self.stop()
                    } else if let Err(e) = self.start(model) {
                        self.message = e;
                    }
                }
            });
        });
        ui.add_space(6.);
        ui.separator();
        ui.add_space(8.);
        if self.tab == 0 {
            self.results(ui, model);
        } else {
            ui.add_enabled_ui(!running, |ui| {
                let height = (ui.available_height() - 70.).max(60.);
                ScrollArea::vertical()
                    .id_salt("finder-options")
                    .max_height(height)
                    .show(ui, |ui| {
                        if self.tab == 1 {
                            self.sources(ui, (height - 145.).max(150.))
                        } else {
                            self.subscription(ui)
                        }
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
        }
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
        ui.checkbox(&mut self.options.require_udp, "Требовать рабочий UDP");
        ui.checkbox(
            &mut self.options.speed_test,
            "Измерять скорость загрузки и отдачи",
        );
        ui.checkbox(
            &mut self.options.continuous,
            "Продолжать поиск и перепроверять серверы",
        );
    }
    fn subscription(&mut self, ui: &mut Ui) {
        ui.checkbox(
            &mut self.options.publish,
            "Публиковать проверенные серверы в Cloudflare",
        );
        if !self.options.publish {
            ui.weak("При включении V2DPI обновляет приватную ссылку вашего Worker, пока работает поиск.");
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
        let progress = format!(
            "Проверено {} из {} · Готово {}",
            r.tested,
            r.candidates,
            r.servers.len()
        );
        if r.servers.is_empty() {
            let space = (ui.available_height() - 136.).max(0.) / 2.;
            ui.add_space(space);
            ui.vertical_centered(|ui| {
                if self.job.is_some() {
                    ui.spinner();
                }
                ui.heading(if r.phase.is_empty() {
                    "Пока нет проверенных серверов"
                } else {
                    &r.phase
                });
                ui.weak(if r.phase.is_empty() {
                    "Запустите поиск по подпискам или добавьте свои VLESS-ссылки."
                } else {
                    &progress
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
                if self.job.is_none() && ui.button("Настроить источники").clicked()
                {
                    self.tab = 1;
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.weak(progress);
            if r.servers.len() >= 2 && ui.add_enabled(!model.busy, Button::new("Использовать для переключения"))
                .on_hover_text("Заменить список автоматического переключения первыми тремя проверенными серверами").clicked() {
                self.message = match model.use_found_servers(&r.servers) {
                    Ok(()) => "Список передан для автоматического переключения".into(),
                    Err(error) => error,
                };
            }
        });
        ScrollArea::vertical()
            .max_height((ui.available_height() - 45.).max(80.))
            .show(ui, |ui| {
                for server in &r.servers {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 176.).max(80.);
                        ui.allocate_ui_with_layout(
                            vec2(width, 38.),
                            Layout::top_down(Align::Min),
                            |ui| {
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
                            },
                        );
                        let key = v2dpi_windows_network::server_identity(&server.uri).ok();
                        let added = key.is_some()
                            && model.settings.servers.iter().any(|s| {
                                v2dpi_windows_network::server_identity(&s.uri).ok() == key
                            });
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
            });
    }
}
