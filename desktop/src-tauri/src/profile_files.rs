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

fn agent_path() -> Result<std::path::PathBuf, String> {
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
    Ok(exe)
}

#[tauri::command]
pub fn prepare_profile_for_agent(
    json: String,
    my_rules: Option<serde_json::Value>,
) -> Result<(), String> {
    if json.len() > MAX_BYTES {
        return Err("Размер профиля превышает 2 МиБ.".into());
    }
    let exe = agent_path()?;
    let dir = tempfile::Builder::new()
        .prefix("V2DPI-profile-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let prompt = write_agent_task(dir.path(), &exe, &json, my_rules).map_err(|e| e.to_string())?;
    copy_text(prompt)?;
    let _ = dir.keep();
    Ok(())
}

fn write_agent_task(
    directory: &std::path::Path,
    agent: &std::path::Path,
    profile: &str,
    my_rules: Option<serde_json::Value>,
) -> std::io::Result<String> {
    std::fs::write(directory.join("original.json"), profile)?;
    let task = if let Some(rules) = my_rules {
        std::fs::write(
            directory.join("my-rules.json"),
            serde_json::to_string_pretty(&serde_json::json!({"myRules":rules}))?,
        )?;
        std::fs::write(directory.join("changes.json"), r#"{"myRules":[]}"#)?;
        include_str!("my_rules_prompt.txt").trim()
    } else {
        std::fs::write(directory.join("candidate.json"), profile)?;
        "Это личный профиль. Измени полную копию candidate.json, проверь её командой check и верни путь к candidate.json для импорта в «Профили»."
    };
    Ok(format!(
        include_str!("agent_prompt.txt"),
        agent = agent.display(),
        directory = directory.display(),
        task = task,
    ))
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

// A single, explicitly requested trial. Closing the dialog stops the disposable
// CLI. The privileged helper also watches the trial socket for EOF.
use std::sync::atomic::{AtomicBool, Ordering};
static PICKING: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn stop_strategy() {
    CANCEL.store(true, Ordering::Release);
}

#[tauri::command]
pub async fn pick_strategy(domain: String) -> Result<serde_json::Value, String> {
    if !v2dpi_update::my_rules::valid_domain(&domain) {
        return Err("Укажите публичный домен".into());
    }
    if PICKING.swap(true, Ordering::AcqRel) {
        return Err("Подбор ещё идёт".into());
    }
    CANCEL.store(false, Ordering::Release);
    let result = tauri::async_runtime::spawn_blocking(move || run_pick(&domain)).await;
    PICKING.store(false, Ordering::Release);
    result.map_err(|e| e.to_string())?
}
fn run_pick(domain: &str) -> Result<serde_json::Value, String> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut cmd = Command::new(agent_path()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args(["zapret-pick", domain])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        if CANCEL.load(Ordering::Acquire) || start.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Подбор остановлен".into());
        }
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let result: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|_| "Не получен результат подбора")?;
    if let Some(e) = result["error"].as_str() {
        return Err(e.to_owned());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::Path};

    #[test]
    fn built_in_handoff_only_prepares_a_patch_even_with_no_prior_rules() {
        for rules in [
            json!([]),
            json!([{"domain":"example.org","outbound":"warp"}]),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let profile = r#"{"routing":{"final":"direct"}}"#;
            let prompt =
                write_agent_task(dir, Path::new("agent"), profile, Some(rules.clone())).unwrap();
            assert!(prompt.contains("changes.json"));
            assert!(!prompt.contains("candidate.json"));
            assert!(!dir.join("candidate.json").exists());
            assert_eq!(
                fs::read_to_string(dir.join("original.json")).unwrap(),
                profile
            );
            for (file, expected) in [("my-rules.json", rules), ("changes.json", json!([]))] {
                let doc: serde_json::Value =
                    serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap();
                assert_eq!(doc, json!({"myRules":expected}));
            }
        }
    }

    #[test]
    fn personal_profile_keeps_its_independent_working_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let prompt = write_agent_task(dir, Path::new("agent"), "{}", None).unwrap();
        assert!(prompt.contains("candidate.json"));
        assert!(!prompt.contains("changes.json"));
        assert!(!dir.join("changes.json").exists());
        assert!(!dir.join("my-rules.json").exists());
        assert_eq!(
            fs::read_to_string(dir.join("candidate.json")).unwrap(),
            "{}"
        );
    }
}
