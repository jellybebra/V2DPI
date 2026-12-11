use std::{
    fs::File,
    io::{Read, Write},
};

const MAX_BYTES: usize = 2 * 1024 * 1024;

#[tauri::command]
pub async fn import_profile_file(window: tauri::Window) -> Result<Option<String>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("JSON", &["json"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    read_profile(file.path()).map(Some)
}

fn read_profile(path: &std::path::Path) -> Result<String, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Размер файла превышает 2 МиБ.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Сохраните файл в кодировке UTF-8.".into())
}

#[tauri::command]
pub fn read_pasted_text() -> Result<String, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if let Ok(files) = clipboard.get().file_list() {
        if let Some(path) = files.first() {
            if files.len() != 1
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                return Err("Выберите один JSON-файл профиля.".into());
            }
            return read_profile(path);
        }
    }
    let text = clipboard.get_text().unwrap_or_default();
    if text.len() > MAX_BYTES {
        return Err("Размер документа превышает 2 МиБ.".into());
    }
    Ok(text)
}

#[tauri::command]
pub async fn export_profile_file(
    window: tauri::Window,
    json: String,
    name: Option<String>,
) -> Result<(), String> {
    let name = name
        .as_deref()
        .filter(|n| !n.starts_with('.') && !n.contains(['/', '\\', ':']) && n.ends_with(".json"));
    save_text(
        window,
        &json,
        name.unwrap_or("v2dpi-profile.json"),
        "JSON",
        "json",
    )
    .await
}

#[tauri::command]
pub async fn export_connection_report(window: tauri::Window, text: String) -> Result<(), String> {
    save_text(window, &text, "V2DPI-report.txt", "Текст", "txt").await
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    if text.len() > MAX_BYTES {
        return Err("Размер документа превышает 2 МиБ.".into());
    }
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_text(text))
        .map_err(|e| format!("Не удалось скопировать текст. {e}"))
}

#[tauri::command]
pub fn prepare_profile_for_agent(json: String) -> Result<(), String> {
    if json.len() > MAX_BYTES {
        return Err("Размер профиля превышает 2 МиБ.".into());
    }
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(if cfg!(windows) {
            "v2dpi-agent.exe"
        } else {
            "v2dpi-agent"
        });
    #[cfg(windows)]
    let exe = std::env::var_os("V2DPI_AGENT_PATH")
        .map(std::path::PathBuf::from)
        .unwrap_or(exe);
    if !exe.is_file() {
        return Err("В этой сборке отсутствует v2dpi-agent.".into());
    }
    let dir = tempfile::Builder::new()
        .prefix("V2DPI-profile-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    for name in ["original.json", "candidate.json"] {
        std::fs::write(dir.path().join(name), &json).map_err(|e| e.to_string())?;
    }
    let prompt = format!(
        "Помоги проверить и исправить мой профиль V2DPI.\n\nЛокальный инструмент V2DPI\n{}\n\nРабочая папка профиля\n{}\n\n\
         Запусти инструмент с аргументом help. В рабочей папке лежат original.json и candidate.json. \
         Изменяй candidate.json. Желательно сначала попытаться подобрать стратегию zapret так, чтобы заработало. Если не получилось, только тогда пускать в VLESS. \
         Для подбора zapret используй zapret-test и сравни с контрольным запросом. Сравни маршрут и ответ проблемного сайта до и после изменения командами trace и test. \
         Верни путь к готовому JSON для импорта в V2DPI и укажи, какой HTTP-код вернул сайт. \
         Оставь текущее подключение включённым.\n\nИсходный код V2DPI\nhttps://github.com/jellybebra/V2DPI",
        exe.display(),
        dir.path().display()
    );
    copy_text(prompt)?;
    let _ = dir.keep();
    Ok(())
}

async fn save_text(
    window: tauri::Window,
    text: &str,
    name: &str,
    label: &str,
    ext: &str,
) -> Result<(), String> {
    if text.len() > MAX_BYTES {
        return Err("Размер документа превышает 2 МиБ.".into());
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_file_name(name)
        .add_filter(label, &[ext])
        .save_file()
        .await
    else {
        return Ok(());
    };
    let path = file.path();
    let dir = path.parent().ok_or("Не найдена папка для сохранения.")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
