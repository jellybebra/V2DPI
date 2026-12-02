use crate::model::{Model, Probe};
use std::{collections::VecDeque, fmt::Write, time::Instant};

pub(super) struct History {
    start: Instant,
    entries: VecDeque<String>,
    connected: bool,
    failure: Option<&'static str>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            entries: VecDeque::from(["+0 с  Запуск V2DPI".into()]),
            connected: false,
            failure: None,
        }
    }
}

impl History {
    fn record(&mut self, text: &str) {
        if self.entries.len() == 40 {
            self.entries.pop_front();
        }
        self.entries
            .push_back(format!("+{} с  {text}", self.start.elapsed().as_secs()));
    }

    pub(super) fn observe(&mut self, model: &Model) {
        if model.enabled != self.connected {
            self.connected = model.enabled;
            self.record(if model.enabled {
                "Соединение установлено"
            } else {
                "Соединение закрыто"
            });
        }
        // Notices can contain a URI, local path or subscription credential.
        let failure = model.notice.as_deref().and_then(|notice| {
            let text = notice.to_lowercase();
            if ![
                "ошиб",
                "не удалось",
                "недоступ",
                "не отвеч",
                "не прош",
                "failed",
                "timeout",
            ]
            .iter()
            .any(|marker| text.contains(marker))
            {
                return None;
            }
            [
                ("dns", "Ошибка DNS"),
                ("tls", "Ошибка TLS"),
                ("https", "Ошибка HTTPS"),
                ("tun", "Ошибка TUN"),
                ("помощник", "Ошибка сетевого помощника"),
                ("ошиб", "Ошибка операции"),
                ("не удалось", "Не удалось выполнить операцию"),
            ]
            .into_iter()
            .find(|(term, _)| text.contains(term))
            .map(|(_, label)| label)
        });
        if failure != self.failure {
            self.failure = failure;
            if let Some(reason) = failure {
                self.record(reason);
            }
        }
    }

    pub(super) fn report(&self, model: &Model) -> String {
        let settings = &model.settings;
        let mut text = format!(
            "V2DPI {} · Windows\nПрокси: {}\nСохранённое состояние: {}\nВыбор сервера: {}\n",
            crate::update::VERSION,
            if model.enabled {
                "подключён"
            } else {
                "отключён"
            },
            if settings.enabled {
                "включён"
            } else {
                "выключен"
            },
            if settings.cascade.enabled {
                "автоматический"
            } else {
                "ручной"
            }
        );
        let profile = model
            .catalog
            .profiles
            .iter()
            .find(|p| p.key() == settings.profile);
        let _ = writeln!(
            text,
            "Профиль: {}",
            profile
                .map(|p| p.name())
                .unwrap_or(if settings.profile.is_empty() {
                    "не выбран"
                } else {
                    "личный"
                })
        );
        text.push_str("\nПоследние проверки серверов\n");
        let active = if settings.cascade.enabled {
            model
                .priority_index
                .and_then(|i| settings.priority_indices().get(i).copied())
        } else {
            settings.selected
        };
        if settings.servers.is_empty() {
            text.push_str("Нет серверов\n");
        }
        for i in 0..settings.servers.len().min(100) {
            let result = match model.probe(i) {
                Probe::Success(ms) => format!("{ms} мс"),
                Probe::Failure(_) => "проверка не прошла".into(),
                Probe::Checking => "идёт проверка".into(),
                Probe::None => "нет результата".into(),
            };
            let flag = if active == Some(i) {
                " (выбран)"
            } else {
                ""
            };
            let _ = writeln!(text, "Сервер {}{flag}: {result}", i + 1);
        }
        if settings.servers.len() > 100 {
            let _ = writeln!(text, "Всего серверов: {}", settings.servers.len());
        }
        text.push_str("\nСобытия с запуска приложения\n");
        for event in &self.entries {
            let _ = writeln!(text, "{event}");
        }
        text
    }
}
