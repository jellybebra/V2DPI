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
    let mut bytes = Vec::new();
    File::open(file.path())
        .and_then(|f| f.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Размер файла превышает 2 МиБ.".into());
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "Сохраните файл в кодировке UTF-8.".into())
}

#[tauri::command]
pub async fn export_profile_file(window: tauri::Window, json: String) -> Result<(), String> {
    if json.len() > MAX_BYTES {
        return Err("Размер документа превышает 2 МиБ.".into());
    }
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .set_file_name("v2dpi-profile.json")
        .add_filter("JSON", &["json"])
        .save_file()
        .await
    else {
        return Ok(());
    };
    let path = file.path();
    let dir = path.parent().ok_or("Не найдена папка для сохранения.")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
